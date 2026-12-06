//! An implementation's own declarations, sharing its interface's admission and runtime owner.

use super::{module, object, DeclarationFiles};
use crate::resolve::{read_under, resolve_within, Origin};
use contract_syntax::{File, Span, UseDecl, UseName};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) fn read(
    path: &Path,
    json: &Value,
    origin: &Origin,
    consulted: &mut Vec<PathBuf>,
    span: Span,
    file: &mut File,
    declarations: &mut DeclarationFiles,
) -> Result<(), String> {
    let names = json["names"].as_array().cloned().unwrap_or_default();
    if names.is_empty() {
        return Ok(());
    }
    let implements = json["implements"].as_str().unwrap_or_default();
    let (interface, range) = implements.rsplit_once('@').unwrap_or_default();
    if interface.is_empty() || range.is_empty() {
        return Err("an implementation's `implements` names an interface and version range".into());
    }
    let Origin::Package {
        name,
        root,
        manifest,
        ..
    } = origin
    else {
        return Err("an implementation belongs to a package".into());
    };
    let package = package_manifest(root, manifest)?;
    let owner = exported_owner(name, root, path, &package)?;
    let dir = path.parent().unwrap_or(root);
    // The package's own interface is read by its path inside the package: a
    // linked package's directory has no `node_modules` above it that
    // installs the package again.
    let specifier = if interface == name {
        let entry = crate::resolve::export(&package["exports"], ".")
            .and_then(|e| e.strip_prefix("./"))
            .ok_or_else(|| format!("the package `{name}` exports no interface as `.`"))?;
        let depth = dir.strip_prefix(root).map_or(0, |d| d.components().count());
        match depth {
            0 => format!("./{entry}"),
            _ => format!("{}{entry}", "../".repeat(depth)),
        }
    } else {
        interface.to_owned()
    };
    let app = declarations
        .boundary
        .clone()
        .unwrap_or_else(|| root.to_path_buf());
    let resolved = resolve_within(
        &specifier,
        dir,
        origin,
        &app,
        consulted,
        declarations.boundary.is_some(),
    )
    .map_err(|(_, message)| message)?;
    consulted.push(resolved.key.clone());
    let shared: Value = serde_json::from_str(
        &declarations
            .read(&resolved, &app)
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    if shared["kind"] != "interface" || shared["name"] != interface {
        return Err(format!(
            "`{implements}` does not resolve to interface `{interface}`"
        ));
    }
    let shared_shapes: Vec<UseName> = object(&shared["shapes"])
        .keys()
        .filter(|name| !object(&json["shapes"]).contains_key(*name))
        .map(|name| UseName {
            name: name.clone(),
            alias: None,
            span,
        })
        .collect();
    // Primitive interface sources can answer this implementation's substitutes too.
    file.uses.push(UseDecl {
        names: shared_shapes,
        namespace: None,
        path: specifier,
        span,
    });
    let targets = json["targets"]
        .as_array()
        .filter(|t| !t.is_empty() && t.iter().all(Value::is_string))
        .ok_or_else(|| {
            "an implementation's `targets` is a nonempty list of target names".to_owned()
        })?;
    let mut policy = shared;
    for (key, value) in object(json) {
        if key != "shapes" {
            policy[key] = value.clone();
        }
    }
    for (name, shape) in object(&json["shapes"]) {
        policy["shapes"][name] = shape.clone();
    }
    for entry in names {
        let covers = match entry.get("targets") {
            None => targets,
            Some(Value::Array(own)) if own.iter().all(|t| t.is_string() && targets.contains(t)) => {
                own
            }
            _ => {
                return Err(
                    "a name's `targets` is a list within its implementation's targets".into(),
                )
            }
        };
        let mut decl = module(&entry, interface, &policy, span)?;
        let mut substitute: Value =
            serde_json::from_str(&decl.substitute).map_err(|e| e.to_string())?;
        substitute["owner"] = owner.clone().into();
        substitute["implementationTargets"] = covers.clone().into();
        decl.substitute = substitute.to_string();
        // A shared type read alone retains none of this implementation's data-only calls.
        decl.view_only = true;
        file.modules.push(decl);
    }
    Ok(())
}

fn package_manifest(root: &Path, manifest: &Path) -> Result<Value, String> {
    let text = read_under(root, manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: not JSON: {e}", manifest.display()))
}

pub(crate) fn exported_owner(
    name: &str,
    root: &Path,
    path: &Path,
    manifest: &Value,
) -> Result<String, String> {
    let exports = &manifest["exports"];
    std::iter::once(".")
        .chain(
            object(exports)
                .keys()
                .map(String::as_str)
                .filter(|k| k.starts_with("./")),
        )
        .find(|key| {
            crate::resolve::export(exports, key)
                .and_then(|p| root.join(p).canonicalize().ok())
                .as_deref()
                == Some(path)
        })
        .map(|key| format!("{name}{}", &key[1..]))
        .ok_or_else(|| "an implementation's exact.json is exported by its package".to_owned())
}

/// The implementations an interface's own package carries, by export subpath.
#[derive(Clone, serde::Serialize)]
pub(crate) struct Endorsed {
    pub subpath: String,
    pub file: PathBuf,
    pub json: Value,
    #[serde(skip)]
    pub digest: String,
}

pub(crate) fn endorsed(
    root: &Path,
    declarations: &mut DeclarationFiles,
) -> Result<Vec<Endorsed>, String> {
    let manifest = package_manifest(root, &root.join("package.json"))?;
    let exports = &manifest["exports"];
    let mut out = Vec::new();
    for key in object(exports).keys() {
        let Some(subpath) = key.strip_prefix("./") else {
            continue;
        };
        let Some(target) =
            crate::resolve::export(exports, key).filter(|target| target.ends_with("/exact.json"))
        else {
            continue;
        };
        let target = target
            .strip_prefix("./")
            .filter(|path| !path.split('/').any(|p| matches!(p, "" | "." | "..")))
            .ok_or_else(|| format!("export `{key}` must name an exact.json inside its package"))?;
        let file = root.join(target);
        let text = declarations
            .read_at(root, &file)
            .map_err(|e| format!("{}: {e}", file.display()))?;
        let implementation: Value = serde_json::from_str(&text)
            .map_err(|e| format!("{}: not JSON: {e}", file.display()))?;
        if implementation["kind"] == "implementation" {
            out.push(Endorsed {
                subpath: subpath.into(),
                file,
                json: implementation,
                digest: crate::plan_digest(text.as_bytes()),
            });
        }
    }
    out.sort_by(|a, b| a.subpath.cmp(&b.subpath));
    Ok(out)
}

/// The declared names a group's members call: each member's name, or the
/// source a field function reads.
pub(crate) fn group_members(json: &Value, group: &str) -> Vec<String> {
    let members: Vec<&Value> = match &json["groups"][group] {
        Value::Array(names) => names.iter().collect(),
        Value::Object(by) => by.values().collect(),
        _ => Vec::new(),
    };
    members
        .into_iter()
        .filter_map(|member| member.as_str().or_else(|| member["over"].as_str()))
        .map(str::to_owned)
        .collect()
}

/// The binding's groups (LLP 1133.011 D10 item 3): each object the binding
/// exports, its members by the name the binding gives them, each a declared
/// name, or a function over a source's field (`{"over": source, "field":
/// f}`, which answers whether it is `true`). A list names its members as
/// they are declared. The binding reads them; Contract names no group.
pub(super) fn groups(json: &Value, file: &File) -> Result<(), String> {
    let declared = |name: &str| file.modules.iter().any(|m| m.declared == name);
    for (group, members) in object(&json["groups"]) {
        let members: Vec<(String, Value)> = match members {
            Value::Array(names) => (names.iter())
                .map(|n| (n.as_str().unwrap_or_default().to_owned(), n.clone()))
                .collect(),
            Value::Object(by) => by.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            _ => return Err(format!("group `{group}` is a list of names or an object")),
        };
        for (member, of) in members {
            let ok = match &of {
                Value::String(name) => declared(name),
                Value::Object(o) => {
                    o["over"].as_str().is_some_and(declared) && o["field"].is_string()
                }
                _ => false,
            };
            if !ok {
                return Err(format!(
                    "group `{group}`'s `{member}` is a declared name, or {{\"over\": a source, \"field\"}}"
                ));
            }
        }
    }
    Ok(())
}
