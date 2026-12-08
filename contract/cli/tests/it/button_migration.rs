//! D9's source sweep: imported components compile in their application, where
//! their props and app-local native modules have meaning.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn sources(path: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(path)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        // An installed package's copy is the package's, not the app's source.
        if path.is_dir() && path.file_name().is_some_and(|n| n == "node_modules") {
            continue;
        }
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "contract")
            && !path.to_string_lossy().ends_with(".test.contract")
        {
            out.push(path);
        }
    }
}

fn imported_sources(
    paths: &[PathBuf],
    mut graph: impl FnMut(&Path) -> contract::SourceGraph,
) -> BTreeSet<PathBuf> {
    let mut paths: Vec<_> = paths.iter().collect();
    // Try conventional roots first; every other candidate still gets a turn.
    paths.sort_by_key(|path| path.file_name().is_none_or(|name| name != "app.contract"));
    let mut completed = BTreeSet::new();
    let mut imported = BTreeSet::new();
    for path in paths {
        if completed.contains(path) {
            continue;
        }
        let graph = graph(path);
        // A failed load may have stopped before a file's remaining imports.
        if graph.errors.is_empty() {
            completed.extend(graph.sources.iter().map(|source| source.path.clone()));
        }
        imported.extend(graph.sources.into_iter().skip(1).map(|source| source.path));
    }
    imported
}

#[test]
fn source_sweep_does_not_reload_completed_imports() {
    let dir = std::env::temp_dir().join(format!("exact-sweep-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let app = dir.join("app.contract");
    let branch = dir.join("a-branch.contract");
    let leaf = dir.join("leaf.contract");
    let other = dir.join("other.contract");
    std::fs::write(
        &app,
        "use Branch from \"./a-branch.contract\"\ncomponent App\n  view\n    Branch()\n",
    )
    .unwrap();
    std::fs::write(
        &branch,
        "use Leaf from \"./leaf.contract\"\ncomponent Branch\n  view\n    Leaf()\n",
    )
    .unwrap();
    std::fs::write(&leaf, "component Leaf\n  view\n    text \"leaf\"\n").unwrap();
    std::fs::write(
        &other,
        "use Leaf from \"./leaf.contract\"\ncomponent Other\n  view\n    Leaf()\n",
    )
    .unwrap();
    let paths = vec![branch.clone(), app.clone(), leaf.clone(), other.clone()];
    let mut read = Vec::new();
    let imported = imported_sources(&paths, |path| {
        read.push(path.to_path_buf());
        contract::source_graph(path)
    });
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(imported, BTreeSet::from([branch, leaf]));
    assert_eq!(
        read,
        vec![app, other],
        "completed imports must not be loaded and scoped again"
    );
}

#[test]
fn source_sweep_revisits_partial_import_graphs() {
    let dir = std::env::temp_dir().join(format!("exact-sweep-partial-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let app = dir.join("app.contract");
    let broken = dir.join("broken.contract");
    let branch = dir.join("branch.contract");
    let leaf = dir.join("leaf.contract");
    std::fs::write(&app, "use Broken from \"./broken.contract\"\nuse Branch from \"./branch.contract\"\ncomponent App\n  view\n    Branch()\n").unwrap();
    std::fs::write(&broken, "use Leaf from \"./leaf.contract\"\nuse Missing from \"./missing.contract\"\ncomponent Broken\n  view\n    Leaf()\n").unwrap();
    std::fs::write(
        &branch,
        "use Leaf from \"./leaf.contract\"\ncomponent Branch\n  view\n    Leaf()\n",
    )
    .unwrap();
    std::fs::write(&leaf, "component Leaf\n  view\n    text \"leaf\"\n").unwrap();
    let paths = vec![app.clone(), broken.clone(), branch.clone(), leaf.clone()];
    let mut read = Vec::new();
    let imported = imported_sources(&paths, |path| {
        read.push(path.to_path_buf());
        contract::source_graph(path)
    });
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(imported, BTreeSet::from([broken.clone(), leaf]));
    assert_eq!(read, vec![app, broken, branch]);
}

#[test]
fn every_app_and_corpus_compiles_and_the_button_migration_is_complete() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let ahead = super::ahead::Ahead::load(&root).unwrap();
    let mut paths = Vec::new();
    for dir in ["apps", "contract/corpus"] {
        sources(&root.join(dir), &mut paths);
    }
    let imported = imported_sources(&paths, contract::source_graph);
    let mut failures = Vec::new();
    let mut compiled = 0;
    for path in paths.iter().filter(|path| !imported.contains(*path)) {
        match ahead.check(path, None) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => {
                failures.push(error);
                continue;
            }
        }
        match contract::compile_path_mapped(path) {
            Ok((plan, map)) => {
                compiled += 1;
                // `contract build`'s report reads a site for every region.
                map.component_code_costs(&plan);
                for (file, span) in map.button_migrations() {
                    failures.push(format!(
                        "{}:{}:{}: styled default button needs appearance=\"none\"",
                        file.display(),
                        span.line,
                        span.col
                    ));
                }
                if path.file_name().is_some_and(|n| n == "terminal.contract") {
                    if let Err(all) = contract::compile_path_terminal(path) {
                        failures.extend(all.into_iter().map(|e| e.to_string()));
                    }
                }
            }
            Err(e)
                if path.ends_with("contract/corpus/origin-collection.contract")
                    || path.ends_with("contract/corpus/origin-collection-set.contract") =>
            {
                super::fmt::origin_collections::assert_port_refusal(&e);
            }
            // An app with an origin collection: the ported compile's map.
            Err(e) if e.id == "lower-collection-port" => {
                match contract::compile_path_ported(path) {
                    Ok(contract::PortCompiled::Collection(app)) => {
                        compiled += 1;
                        for (file, span) in app.map.button_migrations() {
                            failures.push(format!(
                                "{}:{}:{}: styled default button needs appearance=\"none\"",
                                file.display(),
                                span.line,
                                span.col
                            ));
                        }
                    }
                    other => failures.push(format!("{}: {:?}", path.display(), other.map(|_| ()))),
                }
            }
            Err(e) => failures.push(e.to_string()),
        }
    }
    eprintln!(
        "source sweep: {compiled} roots, {} imported source files, {} failures",
        imported.len(),
        failures.len()
    );
    assert!(compiled > 20, "{compiled} roots found");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
