use super::{BakeError, CompileError};
use contract_syntax::Span;
use exact_plan::Plan;
use std::{collections::BTreeMap, path::Path};

pub(super) fn arguments(
    app_root: &Path,
) -> Result<Option<BTreeMap<String, Vec<String>>>, CompileError> {
    let path = app_root.join(".shells/surfaces.json");
    let refusal = |message| CompileError {
        pass: "analyze",
        id: "analyze-surface-declaration".into(),
        message,
        span: Span::default(),
        file: Some(path.as_path().into()),
        related: Box::new([]),
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(refusal(e.to_string())),
    };
    let json: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| refusal(e.to_string()))?;
    let declarations = json.as_object().and_then(|surfaces| {
        surfaces
            .iter()
            .map(|(name, args)| {
                let fields: Option<Vec<_>> = args
                    .as_array()?
                    .iter()
                    .map(|arg| Some(arg.get("name")?.as_str()?.to_owned()))
                    .collect();
                Some((name.clone(), fields?))
            })
            .collect()
    });
    declarations.map(Some).ok_or_else(|| {
        refusal(
            "expected surface names mapped to argument declarations with a `name` string".into(),
        )
    })
}

/// The keys each surface's `Actions` bind (`.shells/keys.json`, written by
/// the game's last GPU build beside `surfaces.json`), each with the actions
/// it drives; empty without one. It feeds a warning only, so an unreadable
/// file is none.
pub(super) fn keys(app_root: &Path) -> BTreeMap<String, BTreeMap<String, Vec<String>>> {
    std::fs::read(app_root.join(".shells/keys.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// The game Rust newer than `.shells/surfaces.json`, when some is: the declaration is the
/// last GPU build's, so it may predate an `Options` edit. Content-stable writes keep an
/// unchanged declaration's time, so newer Rust only says it may be stale.
pub(super) fn newer_rust(app_root: &Path) -> Option<std::path::PathBuf> {
    newer_rust_than(app_root, ".shells/surfaces.json")
}

/// The game Rust newer than the declaration at `declaration` (relative to
/// the app's root), when some is.
pub(super) fn newer_rust_than(app_root: &Path, declaration: &str) -> Option<std::path::PathBuf> {
    fn newest(dir: &Path, best: &mut Option<(std::time::SystemTime, std::path::PathBuf)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                newest(&path, best);
            } else if path.extension().is_some_and(|e| e == "rs") || path.ends_with("Cargo.toml") {
                if let Ok(at) = entry.metadata().and_then(|m| m.modified()) {
                    if best
                        .as_ref()
                        .is_none_or(|(t, p)| at > *t || (at == *t && path < *p))
                    {
                        *best = Some((at, path));
                    }
                }
            }
        }
    }
    let declared = std::fs::metadata(app_root.join(declaration))
        .and_then(|m| m.modified())
        .ok()?;
    let mut best = None;
    newest(&app_root.join("logic"), &mut best);
    best.filter(|(at, _)| *at > declared).map(|(_, path)| path)
}

/// Surface records are runner-owned and default before the module loads.
pub(super) fn shape(plan: &Plan) -> Result<(), BakeError> {
    use exact_engine_api::host_seams::surface_record::{surface_name, SOURCE};
    for row in plan.resources.iter().filter(|r| {
        matches!(
            plan.str(r.source),
            SOURCE | exact_engine_api::host_seams::canvas_performance::SOURCE
        )
    }) {
        let name = plan.str(row.name);
        let source = plan.str(row.source);
        let fail = |message: String| BakeError::Lint {
            site: None,
            id: "bake-surface-record",
            message: format!("resource `{name}`: {message}"),
        };
        let surface = surface_name(plan, row).ok_or_else(|| {
            fail(format!(
                "{source} takes exactly one string-literal surface name"
            ))
        })?;
        if plan.type_(row.ty).kind != exact_plan::TypeKind::Record {
            return Err(fail(format!("{source} must be `as shape` a record")));
        }
        if source == exact_engine_api::host_seams::canvas_performance::SOURCE {
            exact_engine_api::host_seams::canvas_performance::validate(plan, row.ty)
                .map_err(fail)?;
        }
        if !plan.surfaces.iter().any(|s| plan.str(s.name) == surface) {
            return Err(fail(format!("surface `{surface}` is not used by a canvas")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn write_at(path: &Path, at: SystemTime) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    #[test]
    fn newer_rust_than_breaks_equal_mtime_ties_by_path() {
        let base = std::env::temp_dir().join(format!("exact-surface-tie-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let declared_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let newer_at = declared_at + Duration::from_secs(10);
        let newest_at = declared_at + Duration::from_secs(20);

        for (tag, order) in [
            (
                "reverse",
                ["logic/z.rs", "logic/sub/b.rs", "logic/a.rs", "logic/m.rs"],
            ),
            (
                "forward",
                ["logic/a.rs", "logic/m.rs", "logic/sub/b.rs", "logic/z.rs"],
            ),
        ] {
            let app = base.join(tag);
            write_at(&app.join(".shells/surfaces.json"), declared_at);
            for rel in order {
                write_at(&app.join(rel), newer_at);
            }
            assert_eq!(
                newer_rust_than(&app, ".shells/surfaces.json"),
                Some(app.join("logic/a.rs"))
            );
            write_at(&app.join("logic/z.rs"), newest_at);
            assert_eq!(
                newer_rust_than(&app, ".shells/surfaces.json"),
                Some(app.join("logic/z.rs"))
            );
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
