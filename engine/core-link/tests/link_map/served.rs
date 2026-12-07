//! Each origin and served host, built as a product builds and opened with the collection
//! links its plan's census emits, links no entry its declaration does not use: a flat served
//! product and both Notebook origin products link none of the mapped decoder, the extended
//! window checks, the reply-position conversion or the development host's resolution of
//! entries from the plan; a product with a mapped field links the decoder; and only a
//! paged product links the page loop, its decoder and its window application.
use super::*;

const ORIGIN: &str = "engine/interim/origin/tests/fixtures";

// Stripped Linux x86_64 release builds of the same examples.
const SIZE_CONTROLS: &[(&str, u64, u64)] = &[
    // Hello and flat served use the controls from f81db73708cc.
    ("hello-session-host", 7_317_016, 0),
    ("flat-served-host", 8_710_200, 512),
    // Notebook uses the matched controls from da0877459.
    #[cfg(target_env = "gnu")]
    ("notebook-origin-host", 8_615_032, 0),
    #[cfg(target_env = "gnu")]
    ("notebook-projected-host", 8_644_456, 2_048),
];

fn excess_size(name: &str, bytes: u64) -> Option<String> {
    let &(_, base, allowance) = SIZE_CONTROLS.iter().find(|&(host, _, _)| *host == name)?;
    let growth = i128::from(bytes) - i128::from(base);
    println!("{name}: {bytes} B against {base} B ({growth:+} B, allowed {allowance} B)");
    (bytes > base + allowance)
        .then(|| format!("{name} grew by {growth} B, over its allowance of {allowance} B"))
}

#[test]
fn stripped_size_check_refuses_one_byte_over_each_allowance() {
    for &(name, base, allowance) in SIZE_CONTROLS {
        assert_eq!(excess_size(name, base - 1), None);
        assert_eq!(excess_size(name, base + allowance), None);
        let growth = allowance + 1;
        assert_eq!(
            excess_size(name, base + growth),
            Some(format!(
                "{name} grew by {growth} B, over its allowance of {allowance} B"
            ))
        );
    }
}

/// The decoder of a reply with mapped fields.
fn mapped_decoder(section: &Section) -> bool {
    section.of(&["exact_core_fetch", "decode_bound_mapped"])
        || section.of(&["exact_core_fetch", "select", "bound", "fields"])
        || section.of(&["exact_engine_origin", "served"]) && section.names_item("decode_mapped")
}

/// The extended window checks, the reply-position conversion and the development host's
/// resolution of entries from the plan.
fn unselected(section: &Section) -> bool {
    section.of(&["exact_runner", "runner", "origin", "answers"])
        && ["validate_extended", "base_extended"]
            .iter()
            .any(|name| section.names_item(name))
        || section.of(&["exact_collection_api", "source"])
            && ["served_window", "with_served_position"]
                .iter()
                .any(|name| section.names_item(name))
        || section.of(&["exact_engine_origin"]) && section.names_item("for_plan")
}

/// The page loop: the paged decoder and its cursor walk, the paged envelope's reader, the
/// engine's loop and the runner's page window.
fn paging_entry(section: &Section) -> bool {
    section.of(&["exact_core_fetch", "select", "paged"])
        || section.of(&["exact_core_fetch"]) && section.names_item("decode_bound_paged")
        || section.of(&["exact_plan", "collection"]) && section.names_item("decode_paged")
        || section.of(&["exact_engine_origin", "paged"])
        || section.of(&["exact_runner", "runner", "origin", "answers"])
            && ["apply_page_window", "index_window"]
                .iter()
                .any(|name| section.names_item(name))
}

fn check_paging(map: &Map, paged: bool) -> Result<(), String> {
    let linked: Vec<_> = (map.sections.iter())
        .filter(|section| paging_entry(section))
        .map(|section| section.name.as_str())
        .collect();
    match (linked.is_empty(), paged) {
        (false, false) => Err(format!("unselected paging entries {linked:?}")),
        (true, true) => Err("the selected page loop is missing".into()),
        _ => Ok(()),
    }
}

#[test]
fn the_paging_check_refuses_a_page_loop_in_an_unpaged_product() {
    let map = |path: &[&str], name: &str| Map {
        sections: vec![Section {
            path: path.iter().map(|segment| segment.to_string()).collect(),
            object: path[0].to_owned(),
            name: name.into(),
            size: 4,
        }],
        ..Map::default()
    };
    let entries = [
        map(
            &["exact_core_fetch", "select", "paged"],
            "_RNvNtNtCs1_16exact_core_fetch6select5paged4walk",
        ),
        map(
            &["exact_engine_origin", "paged"],
            "_RNvNtCs1_19exact_engine_origin5paged9page_rows",
        ),
        map(
            &["exact_runner", "runner", "origin", "answers"],
            "_RNvMs_Cs1_11OriginState17apply_page_window",
        ),
        map(
            &["exact_plan", "collection", "paging"],
            "_RNvMs_Cs1_14CollectionPlan12decode_paged",
        ),
    ];
    for entry in &entries {
        assert!(
            check_paging(entry, false).is_err(),
            "{:?}",
            entry.sections[0].path
        );
        assert_eq!(check_paging(entry, true), Ok(()));
    }
    let flat = map(
        &["exact_collection_api", "source"],
        "_RNvMs_Cs1_4Plan12convert_flat",
    );
    assert_eq!(check_paging(&flat, false), Ok(()));
    assert!(check_paging(&flat, true).is_err());
}

/// The links `emit` names for the app at `source`, against the stored expression its
/// product is built with.
fn check_emitted(
    emit: impl Fn(&exact_plan::collection::CollectionPlan) -> String,
    source: &std::path::Path,
    stored: &str,
) -> Result<(), String> {
    let compiled = contract::compile_path_collection_mapped(source).unwrap();
    let stored = std::fs::read_to_string(workspace().join(ORIGIN).join(stored)).unwrap();
    match emit(&compiled.plan) {
        emitted if emitted == stored.trim() => Ok(()),
        emitted => Err(format!(
            "emitted {emitted}, not the stored {}",
            stored.trim()
        )),
    }
}

#[test]
fn emitting_the_page_loop_for_a_flat_product_fails_its_links_check() {
    let root = workspace();
    let flat = root.join("session/tests/fixtures/served-products/app.contract");
    let paged = root.join(ORIGIN).join("paged_served.contract");
    let emit = exact_core_link::emit_collection;
    assert_eq!(check_emitted(emit, &flat, "flat_served.expr"), Ok(()));
    assert_eq!(check_emitted(emit, &paged, "paged_served.expr"), Ok(()));
    // The seeds: an emitter that names the page loop for every served plan, and one that
    // names it for none.
    let always = |plan: &_| match emit(plan) {
        links if links.ends_with(".with_paging()") => links,
        links => format!("{links}.with_paging()"),
    };
    let never = |plan: &_| emit(plan).replace(".with_paging()", "");
    let refused = check_emitted(always, &flat, "flat_served.expr").unwrap_err();
    assert!(
        refused.starts_with("emitted exact_engine_origin::CollectionLinks::FLAT.with_paging(),"),
        "{refused}"
    );
    let refused = check_emitted(never, &paged, "paged_served.expr").unwrap_err();
    assert!(
        refused
            .ends_with("not the stored exact_engine_origin::CollectionLinks::FLAT.with_paging()"),
        "{refused}"
    );
}

fn projected_advance(section: &Section) -> bool {
    // Rust v0 puts the boolean const argument immediately after the method name.
    section.of(&["exact_collection_api", "origin"])
        && section.name.contains("15advance_orderedKb1_")
}

fn check_projected_advance(map: &Map, projected: bool) -> Result<(), &'static str> {
    match (map.sections.iter().any(projected_advance), projected) {
        (true, false) => Err("unselected advance_ordered::<true> is linked"),
        (false, true) => Err("selected advance_ordered::<true> is missing"),
        _ => Ok(()),
    }
}

fn projected_reader(section: &Section) -> bool {
    // The projected decoder can inline into the host and leave only its declaration
    // validation. A repeated true const argument may be encoded as a back-reference.
    section.of(&["exact_plan", "collection"])
        && (section.names_item("decode_extended")
            || section.name.contains("8validateKb1_")
            || ["11decode_with", "10read_block"].iter().any(|item| {
                section.name.split_once(item).is_some_and(|(_, args)| {
                    args.starts_with("Kb0_Kb1_")
                        || args.starts_with("Kb1_Kb1_")
                        || args.starts_with("Kb1_KB")
                })
            }))
}

fn check_declaration_reader(map: &Map, projected: bool) -> Result<(), &'static str> {
    if !projected && map.sections.iter().any(projected_reader) {
        return Err("unselected projected collection declaration reader is linked");
    }
    Ok(())
}

#[test]
fn passing_a_projected_reader_to_either_served_host_fails_the_link_check() {
    let reader = |symbol: &str| Map {
        sections: vec![Section {
            path: super::symbol_path(&symbol[2..]).unwrap(),
            object: "exact_plan".into(),
            name: symbol.into(),
            size: 4,
        }],
        ..Map::default()
    };
    let flat =
        "_RINvMs3_NtCs7DA1KVzDUOB_10exact_plan10collectionNtB6_11Declaration8validateKb0_EB8_";
    assert_eq!(check_declaration_reader(&reader(flat), false), Ok(()));
    for symbol in [
        "_RINvMs3_NtCs7DA1KVzDUOB_10exact_plan10collectionNtB6_11Declaration8validateKb1_ECs2zbvm7uT59I_16flat_served_host",
        "_RINvMs_NtCs1_10exact_plan10collectionNtB6_14CollectionPlan11decode_withKb1_Kb1_E",
    ] {
        assert_eq!(
            check_declaration_reader(&reader(symbol), false),
            Err("unselected projected collection declaration reader is linked"),
            "{symbol}"
        );
    }
}

#[test]
fn a_direct_projected_specialization_without_its_wrapper_fails_the_flat_check() {
    // The projected specialization with a caller that supplies its own no-op callback.
    let leaked = "_RINvMs2_NtCs3GschUrmtWN_20exact_collection_api6originNtB6_13OriginInterim15advance_orderedKb1_NCNvB2_7advance0EB8_";
    let flat = leaked.replace("Kb1_", "Kb0_");
    let map = |name: &str| Map {
        sections: vec![Section {
            path: super::symbol_path(&name[2..]).unwrap(),
            object: "exact_collection_api".into(),
            name: name.into(),
            size: 4,
        }],
        ..Map::default()
    };
    assert_eq!(check_projected_advance(&map(&flat), false), Ok(()));
    assert_eq!(
        check_projected_advance(&map(leaked), false),
        Err("unselected advance_ordered::<true> is linked")
    );
    assert_eq!(check_projected_advance(&map(leaked), true), Ok(()));
}

#[test]
fn the_checks_name_the_entries_only_a_served_form_links() {
    let section = |path: &[&str], name: &str| Section {
        path: path.iter().map(|segment| segment.to_string()).collect(),
        object: path[0].to_owned(),
        name: name.to_owned(),
        size: 4,
    };
    let fields = section(&["exact_core_fetch", "select", "bound", "fields"], "_RNv");
    assert!(mapped_decoder(&fields) && !unselected(&fields));
    let window = section(
        &["exact_collection_api", "source"],
        "_RNvMs_Cs1_4Plan13served_window",
    );
    assert!(unselected(&window) && !mapped_decoder(&window));
    let resolve = section(
        &["exact_engine_origin", "links"],
        "_RNvMs_Cs1_15CollectionLinks8for_plan",
    );
    assert!(unselected(&resolve));
    let flat = section(
        &["exact_collection_api", "source"],
        "_RNvMs_Cs1_4Plan12convert_flat",
    );
    assert!(!unselected(&flat) && !mapped_decoder(&flat));
}

#[test]
#[ignore = "builds release products and reads the system linker's map"]
fn served_products_link_the_mapped_decoder_only_when_selected() {
    let root = workspace();
    let linux_sizes = cfg!(all(target_os = "linux", target_arch = "x86_64"));
    let mut failures = Vec::new();
    if linux_sizes {
        let hello = contract::compile_path(&root.join("apps/hello/app.contract"))
            .unwrap()
            .encode();
        let (_, bytes) = measured_product_in("exact-engine-origin", "hello-session-host", &hello);
        failures.extend(excess_size("hello-session-host", bytes));
    }
    let notebook = root.join("apple/tool/tests/origin/default-order/app.contract");
    let cases = [
        (
            "flat-served-host",
            root.join("session/tests/fixtures/served-products/app.contract"),
            "flat_served.expr",
            false,
            false,
            false,
        ),
        (
            "mapped-served-host",
            root.join(ORIGIN).join("mapped_served.contract"),
            "mapped_served.expr",
            true,
            false,
            false,
        ),
        (
            "paged-served-host",
            root.join(ORIGIN).join("paged_served.contract"),
            "paged_served.expr",
            false,
            false,
            true,
        ),
        (
            "notebook-origin-host",
            notebook.clone(),
            "notebook_origin.expr",
            false,
            false,
            false,
        ),
        (
            "notebook-origin-styled-host",
            notebook,
            "notebook_origin.expr",
            false,
            false,
            false,
        ),
        (
            "notebook-projected-host",
            root.join(ORIGIN).join("notebook_projected.contract"),
            "notebook_projected.expr",
            false,
            true,
            false,
        ),
    ];
    let projected_entries: &[(&[&str], &str)] = &[
        (
            &["exact_runner", "runner", "origin", "fold"],
            "apply_projected",
        ),
        (
            &["exact_runner", "runner", "origin", "answers"],
            "projected_window_fits",
        ),
        (
            &["exact_runner", "runner", "origin", "answers"],
            "projected_base",
        ),
        (&["exact_collection_api", "origin"], "advance_projected"),
    ];
    for (name, source, links, mapped, projected, paged) in cases {
        let compiled = contract::compile_path_collection_mapped(&source).unwrap();
        let generated = exact_core_link::emit_collection(&compiled.plan);
        assert_eq!(
            generated,
            std::fs::read_to_string(root.join(ORIGIN).join(links))
                .unwrap()
                .trim()
        );
        let (map, bytes) = measured_product_in("exact-engine-origin", name, &compiled.envelope);
        if linux_sizes {
            failures.extend(excess_size(name, bytes));
        }
        if let Err(reason) = check_declaration_reader(&map, projected) {
            failures.push(format!("{name}: {reason}"));
        }
        if let Err(reason) = check_paging(&map, paged) {
            failures.push(format!("{name}: {reason}"));
        }
        let decoder = map.sections.iter().any(mapped_decoder);
        assert_eq!(decoder, mapped, "{name}: mapped reply decoder");
        let linked: Vec<_> = (map.sections.iter())
            .filter(|section| unselected(section))
            .map(|section| &section.name)
            .collect();
        assert!(linked.is_empty(), "{name}: unselected entries {linked:?}");
        for &(path, entry) in projected_entries {
            let linked = map
                .sections
                .iter()
                .any(|s| s.of(path) && s.names_item(entry));
            assert_eq!(linked, projected, "{name}: projected entry {entry}");
        }
        check_projected_advance(&map, projected)
            .unwrap_or_else(|reason| panic!("{name}: {reason}"));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
