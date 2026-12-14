//! The app's strings tables (LLP 1060 D1): `strings/<locale>.json` beside
//! `app.contract`, each a flat `{ "key": "text with {name}" }`, the base
//! named by `app.json`'s `strings.base` (`en` when it names none). Every
//! table is checked on every compile, whether or not a `t` reads it: the
//! app's TypeScript imports the same files.

use super::{CompileError, Manifest};
use contract_syntax::Span;
use contract_types::strings::Strings;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// The refusal of a base locale with no table names both repairs: the
/// base's table, or `strings.base` naming a table the app has.
fn base_missing<'a>(
    base: &str,
    declared: bool,
    tables: impl Iterator<Item = &'a String>,
) -> String {
    let tables: Vec<_> = tables.collect();
    let named = if declared {
        format!("the base locale is `{base}` (app.json's `strings.base`), and it has no table")
    } else {
        format!(
            "the base locale is `{base}` (app.json names no `strings.base`), and it has no table"
        )
    };
    match tables.as_slice() {
        [] => format!("{named}: add `strings/{base}.json`"),
        [only] => format!(
            "{named}: add `strings/{base}.json`, or make `{only}` the base with `\"strings\": {{ \"base\": \"{only}\" }}` in app.json"
        ),
        [first, ..] => format!(
            "{named}: add `strings/{base}.json`, or make one of {} the base, as in `\"strings\": {{ \"base\": \"{first}\" }}` in app.json",
            tables.iter().map(|t| format!("`{t}`")).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// The tables, `None` for an app without a `strings` directory.
/// `source` is the root `app.contract`, which a manifest refusal names as
/// the driver's own does.
pub(super) fn load(
    app_root: &Path,
    source: &Path,
) -> Result<Option<Arc<Strings>>, Vec<CompileError>> {
    load_in(app_root, source, None)
}

pub(super) fn load_in(
    app_root: &Path,
    source: &Path,
    mut policy: Option<&mut crate::workspace_policy::ActivePolicy>,
) -> Result<Option<Arc<Strings>>, Vec<CompileError>> {
    let (manifest, _) =
        Manifest::read_with_source_in(app_root, policy.as_deref_mut()).map_err(|message| {
            vec![CompileError {
                pass: "app",
                id: "app-manifest".into(),
                message,
                span: Span::default(),
                file: Some(source.into()),
                related: Box::new([]),
            }]
        })?;
    load_tables(app_root, &manifest, policy)
}

pub(super) fn load_with_manifest(
    app_root: &Path,
    manifest: &Manifest,
) -> Result<Option<Arc<Strings>>, Vec<CompileError>> {
    load_tables(app_root, manifest, None)
}

fn load_tables(
    app_root: &Path,
    manifest: &Manifest,
    mut policy: Option<&mut crate::workspace_policy::ActivePolicy>,
) -> Result<Option<Arc<Strings>>, Vec<CompileError>> {
    let refusal = |id: &str, file: &Path, message: String| CompileError {
        pass: "strings",
        id: id.into(),
        message,
        span: Span::default(),
        file: Some(file.into()),
        related: Box::new([]),
    };
    let declared = match manifest.json.pointer("/strings/base") {
        None => None,
        Some(serde_json::Value::String(base)) if is_locale(base) => Some(base.clone()),
        Some(_) => {
            return Err(vec![refusal(
                "strings-base",
                &app_root.join("app.json"),
                "`strings.base` is a BCP 47 locale, as in \"en\" or \"pt-BR\"".into(),
            )])
        }
    };
    let dir = app_root.join("strings");
    let base = declared.clone().unwrap_or_else(|| "en".into());
    let tables = if policy.is_some() {
        dir.to_str()
            .ok_or_else(|| exact_filesystem::refuse("source path must be UTF-8"))
            .and_then(|name| exact_filesystem::Directory::root(name, false))
            .and_then(|directory| directory.names())
            .map(|names| {
                names
                    .into_iter()
                    .map(|name| dir.join(name))
                    .collect::<Vec<_>>()
            })
    } else {
        std::fs::read_dir(&dir)
            .map(|entries| entries.filter_map(|e| e.ok().map(|e| e.path())).collect())
    };
    let entries = match tables {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && declared.is_none() => {
            return Ok(None)
        }
        Err(e) => return Err(vec![refusal("strings-unreadable", &dir, e.to_string())]),
    };
    let mut paths: Vec<_> = entries
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    let mut errors = Vec::new();
    let mut tables = BTreeMap::new();
    for path in &paths {
        let locale = path.file_stem().unwrap_or_default().to_string_lossy();
        if !is_locale(&locale) {
            errors.push(refusal(
                "strings-locale",
                path,
                format!("`{locale}` is not a BCP 47 locale; name a table as in `en.json` or `pt-BR.json`"),
            ));
            continue;
        }
        if tables
            .keys()
            .any(|have: &String| have.eq_ignore_ascii_case(&locale))
        {
            errors.push(refusal(
                "strings-locale",
                path,
                format!("a second table for `{locale}`"),
            ));
            continue;
        }
        match read_table(path, policy.as_deref_mut(), app_root) {
            Ok(table) => {
                for (key, text) in &table {
                    if let Err(message) = exact_plan::strings::validate_message(text) {
                        errors.push(refusal(
                            "strings-message",
                            path,
                            format!("\"{key}\": {message}"),
                        ));
                    }
                }
                tables.insert(locale.into_owned(), table);
            }
            Err(message) => errors.push(refusal("strings-table", path, message)),
        }
    }
    let Some((base, base_table)) = tables
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(&base))
    else {
        errors.push(refusal(
            "strings-base-missing",
            &dir.join(format!("{base}.json")),
            base_missing(&base, declared.is_some(), tables.keys()),
        ));
        return Err(errors);
    };
    let base = base.clone();
    // A translation may lag the base, never lead it: a key or placeholder
    // the base lacks is a typo or a leftover no `t` could ever show.
    for (locale, table) in tables.iter().filter(|(l, _)| **l != base) {
        let path = dir.join(format!("{locale}.json"));
        for (key, text) in table {
            let Some(base_text) = base_table.get(key) else {
                errors.push(refusal(
                    "strings-unknown-key",
                    &path,
                    format!("\"{key}\" is not in {base}.json"),
                ));
                continue;
            };
            let known: Vec<&str> = exact_plan::strings::placeholders(base_text).collect();
            for name in exact_plan::strings::placeholders(text).filter(|n| !known.contains(n)) {
                errors.push(refusal(
                    "strings-placeholder",
                    &path,
                    format!("\"{key}\" has `{{{name}}}`, which its {base}.json text does not"),
                ));
            }
        }
    }
    if !errors.is_empty() {
        errors.truncate(super::MAX_DIAGNOSTICS);
        return Err(errors);
    }
    Ok(Some(Arc::new(Strings { base, tables })))
}

fn read_table(
    path: &Path,
    policy: Option<&mut crate::workspace_policy::ActivePolicy>,
    root: &Path,
) -> Result<BTreeMap<String, String>, String> {
    let bytes =
        crate::workspace_policy::read_app_bytes(policy, root, path).map_err(|e| e.to_string())?;
    let json: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let flat = || "a table is one flat object of texts: { \"key\": \"text\" }".to_string();
    json.as_object()
        .ok_or_else(flat)?
        .iter()
        .map(|(key, text)| Ok((key.clone(), text.as_str().ok_or_else(flat)?.to_owned())))
        .collect()
}

/// `language(-subtag)*`, the shape a host reports (LLP 1027.000.000).
fn is_locale(tag: &str) -> bool {
    let mut subtags = tag.split('-');
    let language = subtags.next().unwrap_or_default();
    (2..=8).contains(&language.len())
        && language.bytes().all(|b| b.is_ascii_alphabetic())
        && subtags
            .all(|s| (1..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric()))
}
