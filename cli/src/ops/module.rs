//! Create the smallest callable app-local package (LLP 1172.008.003 D1).
use exact_diag::{ids, Applicability, Diagnostic, Fix};
use exact_module_schema::{codegen::pascal_slug, local::slug};
use exact_op::{Outcome, Request};
use serde_json::{json, Value};
use std::{fs, io::Write, path::Path};

pub fn run(request: &Request) -> Outcome {
    let app = request.cwd.join(request.string("app").unwrap_or("."));
    let name = request.string("name").unwrap_or_default();
    let package = format!("local/{name}");
    if request.target.as_deref() == Some("inspect") {
        return inspect(&app, name, request).unwrap_or_else(|reason| {
            Outcome::refused(vec![Diagnostic::new(ids::CLI_ARGUMENT_MALFORMED, reason)
                .lost("No module receipt was written.")
                .expected("a checked app and one of ios, macos, android or web")
                .fix(Fix::command(
                    "Check module arguments",
                    Applicability::None,
                    vec!["exact", "help", "module"],
                ))])
        });
    }
    let result = if request.target.as_deref() == Some("new") && request.string("receipt").is_none()
    {
        create(&app, &package)
    } else {
        Err("Use module new <slug> or module inspect <host> [--receipt <file>].".into())
    };
    match result {
        Ok(files) => Outcome::new(
            json!({"package":package,"files":files}),
            format!("Created {package} in modules/{name}/.\n"),
        ),
        Err(reason) => Outcome::refused(vec![Diagnostic::new(ids::CLI_ARGUMENT_MALFORMED, reason)
            .lost("No package was added to app.json.")
            .expected("an unused lowercase slug in an app directory")
            .fix(Fix::command(
                "Check module creation arguments",
                Applicability::None,
                vec!["exact", "help", "module"],
            ))]),
    }
}

fn inspect(app: &Path, name: &str, request: &Request) -> Result<Outcome, String> {
    use exact_module_schema::{local, Target};
    let target = match name {
        "ios" => Target::Ios,
        "macos" => Target::Macos,
        "android" => Target::Android,
        "web" => Target::Web,
        _ => return Err(format!("No app-owned provider host for {name:?}")),
    };
    let plan = contract::compile_path(&app.join("app.contract")).map_err(|e| e.message)?;
    let release = local::inspect(app, &plan, target)?;
    let manifest: Value =
        serde_json::from_slice(&fs::read(app.join("app.json")).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let linked = manifest["link"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|key| key.starts_with("local/"))
        .collect::<Vec<_>>();
    let mut text = format!(
        "App modules for {} on {name}\n",
        release.surface.artifact_id
    );
    for package in &linked {
        text.push_str(&format!("  {package} selected by app.json link\n"));
    }
    for row in &release.surface.entries {
        text.push_str(&format!(
            "  {}  {} {}\n",
            row.package_id, row.symbol_kind, row.symbol_name
        ));
        for command in &row.view_commands {
            text.push_str(&format!("    command {command}\n"));
        }
    }
    if release.surface.entries.is_empty() {
        text.push_str("  No local packages selected.\n");
    }
    for (scheme, route) in &release.protocol_routes {
        text.push_str(&format!("  {scheme} opens {route}\n"));
    }
    for grant in &release.grants {
        text.push_str(&format!("  requires {}\n", json!(grant)));
    }
    let mut files = Vec::new();
    if let Some(output) = request.string("receipt") {
        if target == Target::Web {
            return Err("web providers are pinned in the publication".into());
        }
        let path = request.cwd.join(output);
        let mut file =
            tempfile::NamedTempFile::new_in(path.parent().ok_or("Missing receipt directory")?)
                .map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(&mut file, &release).map_err(|e| e.to_string())?;
        file.persist_noclobber(&path)
            .map_err(|e| format!("{output}: {}", e.error))?;
        files.push(output);
        text.push_str(&format!("Wrote {output}\n"));
    }
    Ok(Outcome::new(
        json!({"target":name,"link":linked,"linked_capabilities":release.delivery_capabilities(),"surface":release,"files":files}),
        text,
    ))
}

fn create(app: &Path, package: &str) -> Result<Vec<String>, String> {
    let name = slug(package)?;
    let manifest = app.join("app.json");
    let info = manifest
        .symlink_metadata()
        .map_err(|e| format!("app.json: {e}"))?;
    if !info.is_file() {
        return Err("Expected a regular app.json file.".into());
    }
    // Keep the original inode locked through rename. A waiter on the previous
    // revision will detect the replacement at the final comparison below.
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&manifest)
        .map_err(|e| e.to_string())?;
    file.lock().map_err(|e| e.to_string())?;
    let mut original = vec![];
    std::io::Read::read_to_end(&mut file, &mut original).map_err(|e| e.to_string())?;
    let mut doc: Value = serde_json::from_slice(&original).map_err(|e| format!("app.json: {e}"))?;
    let packages = doc
        .as_object_mut()
        .ok_or("Expected an object in app.json.")?
        .entry("packages")
        .or_insert(Value::Null);
    match packages {
        Value::Null => *packages = json!([package]),
        Value::Array(ids) if !ids.iter().any(|v| v == package) => ids.push(json!(package)),
        Value::Object(map) if !map.contains_key(package) => {
            map.insert(package.into(), json!({}));
        }
        Value::Array(_) | Value::Object(_) => {
            return Err(format!("app.json already declares {package}"))
        }
        _ => return Err("app.json packages must be an array or object".into()),
    }
    let modules = app.join("modules");
    if !modules.try_exists().map_err(|e| e.to_string())? {
        fs::create_dir(&modules).map_err(|e| e.to_string())?;
    }
    if !modules.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err("Expected a modules directory inside the app.".into());
    }
    let dir = modules.join(name);
    let class = pascal_slug(name);
    let swift = format!(
        r#"import ExactAppModules
import struct ExactModules.CallContext

final class {class}Module: ExactModule {{
    func read(context: CallContext, args: Local{class}_ReadArgs) async throws -> String {{
        "ready"
    }}
}}
"#
    );
    let kotlin = format!(
        r#"package {}

import exact.android.ExactModule
import exact.android.ExactModuleContext

fun exactModule(context: ExactModuleContext): ExactModule = object : ExactModule(context) {{}}

suspend fun read(context: ExactModuleContext): String = "ready"
"#,
        exact_module_schema::local::kotlin_package(name)
    );
    let files = [
        (
            "module.contract".to_string(),
            "module:\n  async read() -> string\n",
        ),
        (
            "web/index.mjs".to_string(),
            "export async function read() { return \"ready\" }\n",
        ),
        (format!("ios/{class}.swift"), swift.as_str()),
        (format!("macos/{class}.swift"), swift.as_str()),
        (format!("android/{class}.kt"), kotlin.as_str()),
    ];
    let mut next = tempfile::NamedTempFile::new_in(app).map_err(|e| e.to_string())?;
    next.as_file()
        .set_permissions(info.permissions())
        .map_err(|e| e.to_string())?;
    writeln!(next, "{doc:#}").map_err(|e| e.to_string())?;
    // Reserving the directory first makes concurrent creators refuse an existing package.
    fs::create_dir(&dir).map_err(|e| format!("modules/{name}: {e}"))?;
    let write = || -> Result<(), String> {
        for (file, source) in &files {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
            fs::File::create_new(path)
                .and_then(|mut f| f.write_all(source.as_bytes()))
                .map_err(|e| e.to_string())?;
        }
        if fs::read(&manifest).map_err(|e| e.to_string())? != original {
            return Err("app.json changed during module creation".into());
        }
        next.persist(&manifest).map_err(|e| e.to_string())?;
        Ok(())
    };
    if let Err(error) = write() {
        let _ = fs::remove_dir_all(dir);
        return Err(error);
    }
    Ok(files
        .iter()
        .map(|(file, _)| format!("modules/{name}/{file}"))
        .collect())
}
