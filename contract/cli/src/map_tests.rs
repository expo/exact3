use super::*;
use std::path::Path;

fn compare(map: &SourceMap, table: &DevelopmentTable, _root: &Path) -> Result<(), String> {
    let offset = |text: &str, line: u32, col: u32| {
        text.split_inclusive('\n')
            .take(line as usize - 1)
            .map(str::len)
            .sum::<usize>() as u32
            + col
            - 1
    };
    for (kind, id) in (0..map.sites.nodes.len())
        .map(|i| (0, i as u64))
        .chain(map.sites.writes.iter().map(|(pc, _)| (1, *pc)))
    {
        let (_, (start, end)) = if kind == 0 {
            map.node(id as usize)
        } else {
            map.write(id)
        }
        .unwrap();
        let text = &map.sources.texts[start.source_id as usize];
        let site = table.get(kind, id).ok_or("missing site")?;
        if Some(site.path.as_str()) != map.sources.home(start.source_id as usize)
            || site.range
                != [
                    offset(text, start.line, start.col),
                    offset(text, end.line, end.end_col),
                ]
            || site.position != [start.line, start.col, end.line, end.end_col]
        {
            return Err("source range differs".into());
        }
    }
    Ok(())
}

#[test]
fn portable_every_compiling_input_constructs_a_matching_table() {
    fn inputs(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                inputs(&path, out);
            } else if path.extension().is_some_and(|e| e == "contract") {
                out.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![];
    for dir in ["apps", "contract/corpus", "contract/reference"] {
        inputs(&root.join(dir), &mut files);
    }
    files.sort();
    let (mut compiled, mut constructed, mut style_writes, mut ported) = (0, 0, 0, 0);
    let mut failures = vec![];
    for path in &files {
        // An app with an origin collection is read as its ported envelope's plan.
        let (plan, map) = match crate::compile_path_mapped(path) {
            Ok(compiled) => compiled,
            Err(e) if e.id == "lower-collection-port" => match crate::compile_path_ported(path) {
                Ok(crate::PortCompiled::Collection(app)) => {
                    ported += 1;
                    (app.plan.plan().clone(), app.map)
                }
                other => {
                    let other = other.map(|_| "an ordinary plan");
                    failures.push(format!("{}: ported: {other:?}", path.display()));
                    continue;
                }
            },
            Err(_) => continue,
        };
        compiled += 1;
        let bytes = plan.encode();
        match map.development_table(&bytes, path.parent().unwrap()) {
            Ok(table) => {
                constructed += 1;
                let table = SourceMap::read_development_table(&table, &bytes).unwrap();
                let (writes, missing) = style_writers(&plan, &table);
                style_writes += writes;
                failures.extend(
                    missing
                        .into_iter()
                        .map(|e| format!("{}: {e}", path.display())),
                );

                if let Err(e) = compare(&map, &table, path.parent().unwrap()) {
                    failures.push(format!("{}: {e}", path.display()));
                }
            }
            Err(e) => failures.push(format!("{}: {e}", path.display())),
        }
    }
    println!(
        "portable inputs {}, compiled {compiled} ({ported} ported), constructed {constructed}",
        files.len()
    );
    println!(
        "compiler style writers {style_writes}; accepted {compiled}/{} inputs",
        files.len()
    );
    assert!(
        compiled >= 119,
        "the census must accept at least 119 corpus inputs"
    );
    assert!(
        style_writes > 0,
        "the census must observe emitted style writers"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn style_writers(plan: &exact_plan::Plan, table: &DevelopmentTable) -> (usize, Vec<String>) {
    let (mut writes, mut failures) = (0, vec![]);
    for (node, row) in plan.nodes.iter().enumerate() {
        for binding in row.bindings.iter().map(|b| plan.binding(b)) {
            if binding.kind != exact_plan::BindingKind::Style {
                continue;
            }
            let id = ((node as u64) << 32) | binding.id as u64;
            let count = [3, 4, 5]
                .into_iter()
                .filter(|kind| table.get(*kind, id).is_some())
                .count();
            if count != 1 {
                failures.push(format!(
                    "node {node} row {} has {count} origins",
                    binding.id
                ));
            }
            writes += 1;
        }
    }
    (writes, failures)
}

#[test]
fn seeded_style_writer_without_an_origin_is_refused() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes");
    let (plan, map) = crate::compile_path_mapped(&root.join("app.contract")).unwrap();
    let bytes = map.development_table(&plan.encode(), &root).unwrap();
    let mut table = SourceMap::read_development_table(&bytes, &plan.encode()).unwrap();
    let (writers, failures) = style_writers(&plan, &table);
    assert!(writers > 0 && failures.is_empty());
    let key = *table
        .entries
        .keys()
        .find(|(kind, _)| (3..=5).contains(kind))
        .unwrap();
    table.entries.remove(&key).unwrap();
    let (seeded_writers, failures) = style_writers(&plan, &table);
    assert_eq!(seeded_writers, writers);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(failures[0].ends_with("has 0 origins"));
    eprintln!("writer census refuses a missing origin: {}", failures[0]);
}

fn resign(bytes: &mut [u8]) {
    let end = bytes.len() - 32;
    let checksum = Sha256::digest(&bytes[..end]);
    bytes[end..].copy_from_slice(&checksum);
}

#[test]
fn portable_public_identities_include_builtins_and_linked_packages() {
    assert!(public_path("exact:content"));
    assert!(public_path("@scope/site-kit/card.contract"));
    #[cfg(unix)]
    {
        let dir = std::env::temp_dir().join(format!("sites-linked-{}", std::process::id()));
        let app = dir.join("app");
        let package = dir.join("package");
        std::fs::create_dir_all(app.join("node_modules")).unwrap();
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"site-kit","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            package.join("index.contract"),
            "component Card\n  view\n    text \"card\"\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(&package, app.join("node_modules/site-kit")).unwrap();
        std::fs::write(
            app.join("app.contract"),
            "use Card from \"site-kit\"\ncomponent App\n  view\n    Card()\n",
        )
        .unwrap();
        let (plan, map) = crate::compile_path_mapped(&app.join("app.contract")).unwrap();
        let bytes = map.development_table(&plan.encode(), &app).unwrap();
        let table = SourceMap::read_development_table(&bytes, &plan.encode()).unwrap();
        assert!(table
            .entries
            .values()
            .any(|s| s.path == "site-kit/index.contract"));
        assert_eq!(compare(&map, &table, &app), Ok(()));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn portable_paths_refuse_absolute_parent_and_platform_paths() {
    for path in [
        "/app.contract",
        "../app.contract",
        "a/../app.contract",
        "C:/app.contract",
        "a\\app.contract",
        "~",
        "a//app.contract",
        "exact:/app.contract",
        "exact:exact:content",
        "exact:../app.contract",
        "exact:C:/app.contract",
        "a/./b",
        "a/~/b",
        "a\0b",
    ] {
        assert!(!public_path(path));
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello");
    let (plan, map) = crate::compile_path_mapped(&root.join("app.contract")).unwrap();
    let plan = plan.encode();
    let mut bytes = map.development_table(&plan, &root).unwrap();
    bytes[49] = b'/';
    resign(&mut bytes);
    assert!(SourceMap::read_development_table(&bytes, &plan).is_err());
}

#[test]
fn portable_sites_match_maps_and_refuse_seeded_shift_and_wrong_digest() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    for app in ["hello", "notes"] {
        let directory = root.join("apps").join(app);
        let (plan, map) = crate::compile_path_mapped(&directory.join("app.contract")).unwrap();
        assert_eq!(map.sites.nodes.len(), plan.nodes.len());
        let mut writes = 0;
        for (index, action) in plan.actions.iter().enumerate() {
            for instruction in exact_plan::bytecode::instructions(plan.code(action.body)) {
                let instruction = instruction.unwrap();
                if instruction.op == exact_plan::Opcode::StoreSlot {
                    let pc = ((index as u64) << 32) | instruction.pc as u64;
                    assert!(map.write(pc).is_some(), "plan write lacks a source range");
                    writes += 1;
                }
            }
        }
        assert_eq!(writes, map.sites.writes.len());
        println!("{app}: {} nodes, {writes} writes", plan.nodes.len());
        let plan = plan.encode();
        let bytes = map.development_table(&plan, &directory).unwrap();
        println!("{app}: {} table bytes", bytes.len());
        let table = SourceMap::read_development_table(&bytes, &plan).unwrap();
        assert_eq!(compare(&map, &table, &directory), Ok(()));
        let mut shifted = bytes.clone();
        let locations_end = shifted.len() - 32 - 33;
        assert_eq!(shifted[locations_end], CONTRACT_REVISION);
        let mut at = 36;
        while at < locations_end {
            let len = u32::from_le_bytes(shifted[at + 9..at + 13].try_into().unwrap()) as usize;
            at += 13 + len;
            for start in [at, at + 4] {
                let n = u32::from_le_bytes(shifted[start..start + 4].try_into().unwrap()) + 1;
                shifted[start..start + 4].copy_from_slice(&n.to_le_bytes());
            }
            at += 24;
        }
        assert_eq!(at, locations_end);
        resign(&mut shifted);
        let shifted = SourceMap::read_development_table(&shifted, &plan).unwrap();
        assert!(
            compare(&map, &shifted, &directory).is_err(),
            "shift seed escaped oracle"
        );
        let check_digest = |reader: &dyn Fn(&[u8]) -> Result<DevelopmentTable, String>| match reader(
            b"another plan",
        ) {
            Err(error) if error.contains("digest") => Ok(()),
            _ => Err("reader accepted the wrong plan"),
        };
        assert_eq!(
            check_digest(&|plan| SourceMap::read_development_table(&bytes, plan)),
            Ok(())
        );
        assert!(check_digest(&|_| SourceMap::read_development_table(&bytes, &plan)).is_err());
        for end in 0..bytes.len() {
            assert!(SourceMap::read_development_table(&bytes[..end], &plan).is_err());
        }
        for index in 0..bytes.len() {
            let mut corrupt = bytes.clone();
            corrupt[index] ^= 1;
            assert!(
                SourceMap::read_development_table(&corrupt, &plan).is_err(),
                "corruption {index}"
            );
        }
        assert!(!String::from_utf8_lossy(&bytes).contains(directory.to_str().unwrap()));
    }
}
