//! Publish a game's listed delivery under one address so its relative imports stay together.
use crate::plan::Plan;
use exact_filesystem::Directory;
use exact_plan::{SurfaceArgsMode, SurfacesRow, Value};
use std::{collections::BTreeMap, path::Path};

type Files = BTreeMap<String, Vec<u8>>;

#[derive(Debug, Clone)]
pub(super) struct Delivery {
    pub(super) url: String,
    pub(super) messages: BTreeMap<String, serde_json::Value>,
}

pub(super) struct Selected {
    pub(super) site: usize,
    pub(super) options: String,
    pub(super) scale: Option<exact_plan::Code>,
    pub(super) delivery: Delivery,
}

pub(super) fn select(
    plan: &Plan,
    name: &str,
    row: &serde_json::Value,
    app: &Path,
    inputs: &mut Files,
    assets: &mut Files,
    static_only: bool,
) -> Result<Option<Selected>, String> {
    let mut sites = plan.nodes.iter().enumerate().filter_map(|(site, node)| {
        let surface = plan.surface(node.surface?);
        (plan.str(surface.name) == name).then_some((site, surface))
    });
    let Some((site, surface)) = sites.next() else {
        return Ok(None);
    };
    if static_only {
        return Err("a bundled world needs a live standalone document".into());
    }
    if sites.next().is_some() || crate::projection::props::idref::repeated_site(plan, site) {
        return Err("a bundled surface name needs one canvas outside a repeated region".into());
    }
    let dir = row["dir"].as_str().ok_or("declare a bundle directory")?;
    let (options, scale) = options(plan, surface)?;
    Ok(Some(Selected {
        site,
        options,
        scale,
        delivery: publish(app, dir, inputs, assets)?,
    }))
}

fn options(
    plan: &Plan,
    surface: &SurfacesRow,
) -> Result<(String, Option<exact_plan::Code>), String> {
    if surface.args.is_empty() {
        return Ok((String::new(), None));
    }
    if surface.mode != SurfaceArgsMode::Named {
        return Err("a bundled world takes named literal options".into());
    }
    let mut options = serde_json::Map::new();
    let mut scale = None;
    for id in surface.args.iter() {
        let arg = plan.surface_arg(id);
        let name = plan.str(arg.name);
        let why = || format!("world option {name} needs a literal number, boolean or string");
        if !exact_plan::is_literal(plan, plan.code(arg.expr)) {
            if name == "renderScale" {
                scale = Some(arg.expr);
                continue;
            }
            return Err(why());
        }
        let value = crate::bindings::constant_value(plan, arg.expr).ok_or_else(why)?;
        let value = match value {
            Value::Number(n) if n.is_finite() => serde_json::json!(n),
            Value::Bool(b) => b.into(),
            v => v.as_str().ok_or_else(why)?.into(),
        };
        options.insert(name.to_owned(), value);
    }
    Ok((serde_json::Value::Object(options).to_string(), scale))
}

pub(super) fn publish(
    app: &Path,
    dir: &str,
    inputs: &mut Files,
    assets: &mut Files,
) -> Result<Delivery, String> {
    let root = Directory::root(app.to_str().ok_or("app path must be UTF-8")?, false)
        .map_err(|e| e.to_string())?;
    let (parent, leaf) = root.parent(dir, false).map_err(|e| format!("{dir}: {e}"))?;
    let bundle = parent
        .child(&leaf, false)
        .map_err(|e| format!("{dir}: {e}"))?;
    let manifest = bundle
        .read("bridge.json")
        .map_err(|e| format!("{dir}/bridge.json: {e}"))?;
    #[derive(serde::Deserialize)]
    struct Bridge {
        files: Vec<String>,
        #[serde(default, rename = "messagesIn")]
        messages: BTreeMap<String, serde_json::Value>,
    }
    let bridge: Bridge =
        serde_json::from_slice(&manifest).map_err(|e| format!("{dir}/bridge.json: {e}"))?;
    let mut files = BTreeMap::new();
    for name in bridge.files {
        if files.contains_key(&name) {
            return Err(format!("bridge.json lists {name} twice"));
        }
        let bytes = if name == "bridge.json" {
            manifest.clone()
        } else {
            let (parent, leaf) = bundle
                .parent(&name, false)
                .map_err(|e| format!("{name}: {e}"))?;
            parent
                .read(&leaf)
                .map_err(|e| format!("{dir}/{name}: {e}"))?
        };
        files.insert(name, bytes);
    }
    if !files.contains_key("embed.mjs") {
        return Err("bridge.json must list embed.mjs".into());
    }
    let prefix = format!(
        "worlds/{}",
        crate::witness::canonical_artifact_digest(&files)
    );
    inputs.insert(format!("{dir}/bridge.json"), manifest);
    for (name, bytes) in files {
        inputs.insert(format!("{dir}/{name}"), bytes.clone());
        assets.insert(format!("{prefix}/{name}"), bytes);
    }
    Ok(Delivery {
        url: format!("/{prefix}/embed.mjs"),
        messages: bridge.messages,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn listed_game_files_share_an_address_and_remain_inside_the_bundle() {
        let app = tempfile::tempdir().unwrap();
        let dir = app.path().join("preview");
        fs::create_dir_all(dir.join("chunks")).unwrap();
        fs::write(
            dir.join("embed.mjs"),
            b"export { mount } from './chunks/game.mjs'",
        )
        .unwrap();
        fs::write(dir.join("chunks/game.mjs"), b"first").unwrap();
        fs::write(dir.join("unused"), b"unlisted").unwrap();
        let manifest = |list: &[&str]| {
            fs::write(
                dir.join("bridge.json"),
                serde_json::json!({"files":list}).to_string(),
            )
            .unwrap();
        };
        let stage = || {
            let (mut inputs, mut assets) = (Files::new(), Files::new());
            let url = publish(app.path(), "preview", &mut inputs, &mut assets)?;
            Ok::<_, String>((url.url, inputs, assets))
        };
        manifest(&["embed.mjs", "chunks/game.mjs", "bridge.json"]);
        let (url, inputs, assets) = stage().unwrap();
        let prefix = url
            .trim_start_matches('/')
            .strip_suffix("embed.mjs")
            .unwrap();
        assert_eq!(assets.len(), 3);
        assert_eq!(assets[&format!("{prefix}chunks/game.mjs")], b"first");
        assert!(inputs.contains_key("preview/bridge.json"));
        assert!(!inputs.contains_key("preview/unused"));
        fs::write(dir.join("chunks/game.mjs"), b"second").unwrap();
        assert_ne!(stage().unwrap().0, url);
        manifest(&["embed.mjs", "../app.json"]);
        assert!(stage().unwrap_err().contains("../app.json"));
        manifest(&["chunks/game.mjs"]);
        assert!(stage().unwrap_err().contains("embed.mjs"));
    }
}
