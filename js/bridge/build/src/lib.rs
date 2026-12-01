#![forbid(unsafe_code)]
//! Build-time linking of TypeScript modules for the runtime bridge.
use exact_js_bridge::{Manifest, ModuleDiagnostic, Started};
use exact_js_compile::compile_graph_for_authoring;
use exact_js_syntax::{
    modules::{self, Source},
    Diagnostic, Options, Span,
};
use exact_js_vm::{verify_with_units, Realm};
use exact_js_vm_api::{platform, *};
use std::collections::{BTreeMap, BTreeSet};

type Build<T> = Result<T, Vec<Diagnostic>>;
fn diagnostic(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, message, Span::default())
}
fn refused(r: Refusal) -> Vec<Diagnostic> {
    vec![diagnostic(
        "s2.verification",
        format!("{}: {}", r.code, r.message),
    )]
}

fn diagnostics(errors: Vec<ModuleDiagnostic>) -> Vec<Diagnostic> {
    errors
        .into_iter()
        .map(|e| diagnostic(e.code, e.message))
        .collect()
}

/// Bundle a TypeScript entry and its resolved graph into portable bytecode.
/// Application imports are resolved relative to the importing module's name.
pub fn bundle(
    manifest: &Manifest,
    entry: &Source,
    resolve: impl FnMut(&str, &str) -> Option<Source>,
) -> Build<Vec<u8>> {
    let bytes = compile(manifest, entry, resolve)?;
    let code = verify_with_units(&bytes, manifest.grants()).map_err(refused)?;
    manifest.check_entries(&code).map_err(refused)?;
    Ok(bytes)
}

fn compile(
    manifest: &Manifest,
    entry: &Source,
    mut resolve: impl FnMut(&str, &str) -> Option<Source>,
) -> Build<Vec<u8>> {
    if !entry.name.ends_with(".ts") && !entry.name.ends_with(".mts") {
        return Err(vec![diagnostic(
            "s2.entry",
            "Name the TypeScript entry with .ts or .mts",
        )]);
    }
    let grants = manifest.grants();
    let options = Options {
        platform_units: grants & platform::AUTHOR_UNITS,
        declared_locales: grants & BuiltinUnit::Intl as u32 != 0,
        computed_global_units: Some(grants),
        ..Default::default()
    };
    let mut shells = BTreeMap::<&str, String>::new();
    let mut bindings = Vec::new();
    let internal: Vec<_> = (0..manifest.entries.len())
        .map(|i| format!("hostEntry{i}"))
        .collect();
    let mut operations = BTreeSet::new();
    for (entry, local) in manifest.entries.iter().zip(&internal) {
        if platform::MODULES.iter().any(|(_, m)| *m == entry.module)
            || !operations.insert(entry.operation)
            || exact_js_platform::UNITS
                .iter()
                .flat_map(|u| u.entries)
                .any(|e| e.operation == entry.operation)
        {
            return Err(vec![diagnostic(
                "s2.host-entry",
                format!(
                    "{}: choose a unique application module and operation",
                    entry.name
                ),
            )]);
        }
        let params = (0..entry.parameters.len())
            .map(|i| format!("p{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let shell = shells.entry(entry.module).or_default();
        use std::fmt::Write;
        writeln!(
            shell,
            "function {local}({params}) {{}} export {{ {local} as {:?} }};",
            entry.name
        )
        .unwrap();
        let mut binding = entry.binding();
        binding.name = local;
        bindings.push(binding);
    }
    let mut cache = BTreeMap::new();
    let mut get = |from: &str, name: &str| {
        if platform::MODULES
            .iter()
            .any(|(unit, module)| *module == name && grants & *unit as u32 == 0)
        {
            return None;
        }
        if let Some(unit) = exact_js_platform::UNITS.iter().find(|u| u.module == name) {
            return Some(Source {
                name: name.into(),
                text: unit.source.into(),
            });
        }
        if let Some(shell) = shells.get(name) {
            return Some(Source {
                name: name.into(),
                text: shell.clone(),
            });
        }
        cache
            .entry((from.to_owned(), name.to_owned()))
            .or_insert_with(|| resolve(from, name))
            .clone()
    };
    let mut graph = modules::link(&entry.name, &entry.text, &options, &mut get)?;
    let mut installed = 0;
    loop {
        // The units the program names, and the ones the build chooses for them.
        let named = graph.program.analysis.required_units & platform::AUTHOR_UNITS;
        let required = named | (platform::with_dependencies(named) & platform::CHOSEN);
        if required & !installed == 0 {
            break;
        }
        installed |= required;
        let mut imports = String::new();
        let mut missing = Vec::new();
        for (unit, name) in platform::MODULES {
            if installed & unit as u32 == 0 {
                continue;
            }
            if get("", name).is_none() {
                missing.push(diagnostic(
                    "s2.platform-unit",
                    format!("{name} has no source. Register it in the platform units"),
                ));
            }
            imports.push_str(&format!("import {name:?};\n"));
        }
        if !missing.is_empty() {
            return Err(missing);
        }
        graph = modules::link_with_prelude(&entry.name, &entry.text, &imports, &options, &mut get)?;
    }
    // The artifact names the units the build chose for it beside the ones
    // the program names.
    graph.program.analysis.required_units |= installed & platform::CHOSEN;
    let embedded = |name: &str| graph.parts.iter().any(|p| p.name == name);
    let entries: Vec<_> = manifest
        .entries
        .iter()
        .copied()
        .filter(|e| embedded(e.module))
        .collect();
    bindings.retain(|e| embedded(e.module));
    bindings.extend(
        exact_js_platform::UNITS
            .iter()
            .filter(|u| embedded(u.module))
            .flat_map(|u| u.entries.iter().copied()),
    );
    manifest
        .providers_for(graph.program.analysis.required_units)
        .map_err(diagnostics)?;
    let (artifact, _) = compile_graph_for_authoring(&graph, &bindings)?;
    Realm::encode_with_host_entries(&artifact, &entries).map_err(refused)
}

pub fn start(
    manifest: &Manifest,
    entry: &Source,
    resolve: impl FnMut(&str, &str) -> Option<Source>,
    limits: Limits,
    inputs: SessionInputs,
    host: &mut dyn Host,
) -> Build<Started> {
    let bytes = compile(manifest, entry, resolve)?;
    manifest
        .load(&bytes, limits, inputs, host)
        .map_err(diagnostics)
}
