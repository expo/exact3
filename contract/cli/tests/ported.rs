//! A device tool calls `compile_path_ported` where it called `compile_path_mapped`: every
//! app under `apps/` that the ordinary entry compiles compiles through the ported entry to
//! the same plan bytes, map, omission records and selection table, and an app the ordinary
//! entry refuses is refused by the same id, except an app with an origin collection: the
//! ordinary entry refuses it with `lower-collection-port`, and the ported entry compiles it
//! to an envelope its engine opens, an account envelope through its account framing. The seeds are a ported entry whose ordinary plan differs
//! by one string, one whose sites keep no omissions, and one whose envelope does not open.

use contract::{CompileError, PortCompiled};
use contract_lower::CaptureSites;
use exact_plan::collection::{Admission, CollectionPlan};
use std::path::{Path, PathBuf};

type Ported = fn(&Path) -> Result<PortCompiled, Vec<CompileError>>;

/// The fewest apps under `apps/` the ordinary entry compiles; the census is refused under it.
const FLOOR: usize = 60;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every `app.contract` under `dir`, sorted.
fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = (std::fs::read_dir(dir).unwrap())
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            sources(&path, found);
        } else if path.file_name().is_some_and(|name| name == "app.contract") {
            found.push(path);
        }
    }
}

/// What an app compiled to when both entries agree on it.
#[derive(Debug, PartialEq)]
enum Agreed {
    /// The same plan bytes, map, omission records and selection table.
    Ordinary,
    /// The ordinary entry refuses the collection, and the ported envelope opens.
    Collection,
    /// Both refuse it by the same id.
    Refused,
}

/// How `ported` differs from `compile_path_mapped` on `path`, if it does.
fn compared(path: &Path, ported: Ported) -> Result<Agreed, String> {
    match (contract::compile_path_mapped(path), ported(path)) {
        (Ok((plan, map)), Ok(PortCompiled::Ordinary(again, again_map))) => {
            let (bytes, again_bytes) = (plan.encode(), again.encode());
            if bytes != again_bytes {
                return Err("the plan bytes differ".into());
            }
            if map.json(&bytes) != again_map.json(&again_bytes) {
                return Err("the maps differ".into());
            }
            if map.omitted_style_record_count() != again_map.omitted_style_record_count() {
                return Err("the omission records differ".into());
            }
            let app = path.parent().unwrap();
            if map.selection_table(&bytes, app) != again_map.selection_table(&again_bytes, app) {
                return Err("the selection tables differ".into());
            }
            Ok(Agreed::Ordinary)
        }
        (Err(ordinary), Ok(PortCompiled::Collection(app)))
            if ordinary.id == "lower-collection-port" =>
        {
            let opened = CollectionPlan::decode_with_account(
                &app.envelope,
                Admission::Open,
                CollectionPlan::decode,
            )
            .map_err(|e| format!("the envelope does not open: {e}"))?;
            match opened == app.plan {
                true => Ok(Agreed::Collection),
                false => Err("the envelope opens another plan".into()),
            }
        }
        (Err(ordinary), Err(port)) if port.iter().any(|error| ordinary.id == error.id) => {
            Ok(Agreed::Refused)
        }
        (ordinary, port) => Err(format!(
            "ordinary {:?}, ported {:?}",
            ordinary.map(drop).map_err(|e| e.id),
            port.map(|c| matches!(c, PortCompiled::Collection(_)))
                .map_err(|errors| errors.into_iter().map(|error| error.id).collect::<Vec<_>>())
        )),
    }
}

/// How many apps under `dir` compiled alike through both entries, ordinary and with a
/// collection, or each difference by app; fewer than `floor` ordinary apps is a difference.
fn census(dir: &Path, floor: usize, ported: Ported) -> Result<(usize, usize), Vec<String>> {
    let mut found = Vec::new();
    sources(dir, &mut found);
    let (mut ordinary, mut collections) = (0, 0);
    let mut differences = Vec::new();
    for path in &found {
        match compared(path, ported) {
            Ok(Agreed::Ordinary) => ordinary += 1,
            Ok(Agreed::Collection) => collections += 1,
            Ok(Agreed::Refused) => {}
            Err(difference) => differences.push(format!("{}: {difference}", path.display())),
        }
    }
    if ordinary < floor {
        differences.push(format!(
            "{ordinary} of {} apps compiled, under {floor}",
            found.len()
        ));
    }
    match differences.is_empty() {
        true => Ok((ordinary, collections)),
        false => Err(differences),
    }
}

#[test]
fn every_app_compiles_to_the_same_plan_through_the_ported_entry() {
    let (ordinary, collections) =
        census(&root().join("apps"), FLOOR, contract::compile_path_ported).unwrap();
    println!("{ordinary} apps compiled alike, {collections} with a collection");
}

#[test]
fn a_ported_entry_whose_plan_differs_is_refused() {
    let seeded: Ported = |path| match contract::compile_path_ported(path)? {
        PortCompiled::Ordinary(mut plan, map) => {
            plan.strings.push("seed");
            Ok(PortCompiled::Ordinary(plan, map))
        }
        collection => Ok(collection),
    };
    let refused = census(&root().join("apps"), FLOOR, seeded).unwrap_err();
    let differ = (refused.iter())
        .filter(|r| r.ends_with("the plan bytes differ"))
        .count();
    assert!(differ >= FLOOR, "{refused:#?}");
    // The seed compiles no app as the ordinary entry does, so the floor refuses it too.
    assert!(refused[differ..]
        .iter()
        .all(|r| r.contains("apps compiled, under")));
    println!("{differ} apps refused, and the census under its floor");
}

/// The ported entry given sites that keep no omitted style rows keeps the plan bytes and
/// the map: each app whose lowering omits an inherited style row is refused by its records.
#[test]
fn a_ported_entry_that_keeps_no_omissions_is_refused() {
    let seeded: Ported =
        |path| PortCompiled::captured(path, CaptureSites::Mapped).map_err(|error| vec![error]);
    let refused = census(&root().join("apps"), FLOOR, seeded).unwrap_err();
    assert!(!refused.is_empty());
    let omitted = |r: &String| r.ends_with("the omission records differ");
    assert!(refused.iter().all(omitted), "{refused:#?}");
    println!("seed refused: {refused:#?}");
}

/// Copy the directory `from` to `to`, files and directories.
fn copied(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let into = to.join(path.file_name().unwrap());
        match path.is_dir() {
            true => copied(&path, &into),
            false => drop(std::fs::copy(&path, &into).unwrap()),
        }
    }
}

/// A corpus holding the session's Notes fixture beside an ordinary app, as `apps/` will
/// when its first collection app joins: the census accepts the pair the collection compiles
/// to, and refuses a ported envelope that does not open.
#[test]
fn a_collection_app_in_the_corpus_is_accepted_and_an_envelope_that_does_not_open_refused() {
    let corpus = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ported-collection-corpus");
    let _ = std::fs::remove_dir_all(&corpus);
    copied(
        &root().join("session/tests/fixtures/origin-notes"),
        &corpus.join("notes"),
    );
    copied(&root().join("apps/hello"), &corpus.join("hello"));
    let accepted = census(&corpus, 1, contract::compile_path_ported);
    assert_eq!(accepted, Ok((1, 1)));
    let seeded: Ported = |path| match contract::compile_path_ported(path)? {
        PortCompiled::Collection(mut app) => {
            app.envelope.truncate(app.envelope.len() / 2);
            Ok(PortCompiled::Collection(app))
        }
        ordinary => Ok(ordinary),
    };
    let refused = census(&corpus, 1, seeded).unwrap_err();
    assert_eq!(refused.len(), 1, "{refused:#?}");
    assert!(
        refused[0].contains("notes/app.contract: the envelope does not open"),
        "{refused:#?}"
    );
    std::fs::remove_dir_all(&corpus).unwrap();
    println!("accepted {accepted:?}; seed refused: {refused:#?}");
}

/// Notebook signed in compiles to an account envelope, which the census opens through its
/// account framing; the origin reader alone refuses it, as the census did before it read one.
#[test]
fn an_account_app_in_the_corpus_is_opened_through_its_account_framing() {
    let corpus = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ported-account-corpus");
    let _ = std::fs::remove_dir_all(&corpus);
    copied(
        &root().join("apps/notebook-auth"),
        &corpus.join("notebook-auth"),
    );
    copied(&root().join("apps/hello"), &corpus.join("hello"));
    assert_eq!(
        census(&corpus, 1, contract::compile_path_ported),
        Ok((1, 1))
    );
    let path = corpus.join("notebook-auth/app.contract");
    let Ok(PortCompiled::Collection(app)) = contract::compile_path_ported(&path) else {
        panic!("Notebook signed in compiles to no collection");
    };
    assert!(app.plan.account_partition().is_some());
    assert!(CollectionPlan::decode(&app.envelope, Admission::Open).is_err());
    std::fs::remove_dir_all(&corpus).unwrap();
}

/// The session's Notes fixture: the ordinary entry refuses its collection, and the ported
/// entry compiles the envelope its engine opens, with the map named against its directory.
#[test]
fn an_app_with_an_origin_collection_compiles_to_its_envelope() {
    let dir = root().join("session/tests/fixtures/origin-notes");
    let path = dir.join("app.contract");
    let refused = contract::compile_path_mapped(&path).err().map(|e| e.id);
    assert_eq!(refused.as_deref(), Some("lower-collection-port"));
    let Ok(PortCompiled::Collection(app)) = contract::compile_path_ported(&path) else {
        panic!("the fixture compiles to an envelope");
    };
    let opened = CollectionPlan::decode(&app.envelope, Admission::Open).unwrap();
    assert_eq!(opened, app.plan);
    assert_eq!(app.plan.declaration().name, "notes");
    assert_eq!(app.directory, dir.canonicalize().unwrap());
    let bytes = app.plan.plan().encode();
    let table = app.map.development_table(&bytes, &app.directory).unwrap();
    contract::SourceMap::read_development_table(&table, &bytes).unwrap();
}

#[test]
fn an_ordered_collection_compiles_and_opens_in_both_directions() {
    let path = root().join("contract/corpus/origin-collection-order.contract.in");
    let source = std::fs::read_to_string(&path).unwrap();
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR")).join("origin-collection-orders");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut encodings = Vec::new();
    for (name, spelling) in [
        ("newest", "updatedAt desc"),
        ("oldest", "updatedAt asc"),
        ("implicit", "updatedAt"),
        ("text", "title desc"),
        ("key", "id desc"),
    ] {
        let path = scratch.join(format!("{name}.contract"));
        std::fs::write(&path, source.replace("updatedAt desc", spelling)).unwrap();
        let app = contract::compile_path_collection_mapped(&path)
            .unwrap_or_else(|error| panic!("{name} order was refused: {error}"));
        let opened = CollectionPlan::decode(&app.envelope, Admission::Open).unwrap();
        assert_eq!(opened, app.plan);
        encodings.push(app.envelope);
    }
    assert_ne!(encodings[0], encodings[1], "the direction was lost");
    assert_eq!(encodings[1], encodings[2]);
    assert_ne!(encodings[0], encodings[3], "the order field was lost");
    assert_ne!(encodings[0], encodings[4], "the order field was lost");
}

#[test]
fn the_implicit_collection_order_has_the_primary_order_plan_bytes() {
    let path = root().join("contract/corpus/origin-collection-order.contract.in");
    let source = std::fs::read_to_string(&path).unwrap();
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR")).join("default-collection-orders");
    std::fs::create_dir_all(&scratch).unwrap();
    let plain = source.replace(
        "collection notes: Note\n  key id\n",
        "collection notes: Note key id origin\n",
    );
    let mut encodings = Vec::new();
    for (index, order) in ["", "  order (id)\n", "  order (id asc)\n"]
        .into_iter()
        .enumerate()
    {
        let path = scratch.join(format!("default-{index}.contract"));
        std::fs::write(&path, plain.replace("  order (updatedAt desc)\n", order)).unwrap();
        encodings.push(
            contract::compile_path_collection_mapped(&path)
                .unwrap()
                .envelope,
        );
    }
    assert_eq!(encodings[0], encodings[1]);
    assert_eq!(encodings[0], encodings[2]);
}

#[test]
fn collection_order_refusals_name_the_fix_at_the_order_line() {
    let path = root().join("contract/corpus/origin-collection-order.contract.in");
    let source = std::fs::read_to_string(&path).unwrap().replace(
        "collection notes: Note:\n  key id\n",
        "collection notes: Note key id origin:\n",
    );
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR")).join("refused-collection-orders");
    std::fs::create_dir_all(&scratch).unwrap();
    for (name, source, id, remedy, line) in [
        (
            "two",
            source.replace("updatedAt desc", "id, updatedAt desc"),
            "syntax-collection-order-field-count",
            "one field",
            7,
        ),
        (
            "missing",
            source.replace("updatedAt desc", "unspecified desc"),
            "type-collection-order-field",
            "declared string or number",
            7,
        ),
        (
            "optional",
            source.replace("updatedAt: number", "updatedAt: option<number>"),
            "type-collection-order-field",
            "declared string or number",
            7,
        ),
        (
            "list",
            source.replace("updatedAt: number", "updatedAt: number[]"),
            "type-collection-order-field",
            "declared string or number",
            7,
        ),
        (
            "record",
            source
                .replace("updatedAt: number", "updatedAt: Stamp")
                .replace(
                    "type Note = {",
                    "type Stamp = { tick: number }\ntype Note = {",
                ),
            "type-collection-order-field",
            "declared string or number",
            8,
        ),
        (
            "served-desc",
            source
                .replace("key id origin", "key id from fetchNotes()")
                .replace("updatedAt desc", "id desc"),
            "syntax-collection-order-key",
            "order (id)",
            7,
        ),
        (
            "served-field",
            source
                .replace("key id origin", "key id from fetchNotes()")
                .replace("updatedAt desc", "updatedAt asc"),
            "syntax-collection-order-key",
            "order (id)",
            7,
        ),
    ] {
        let path = scratch.join(format!("{name}.contract"));
        std::fs::write(&path, source).unwrap();
        let error = contract::compile_path_collection_mapped(&path)
            .err()
            .unwrap_or_else(|| panic!("{name} order compiled"));
        assert_eq!((error.id.as_str(), error.span.line), (id, line), "{error}");
        assert!(error.message.contains(remedy), "{error}");
    }
}
