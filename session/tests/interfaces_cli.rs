//! Studio's four rows on the fixture and notes, through the built CLI.
mod support;
use std::path::Path;
use support::walk::interfaces::{
    self,
    fixtures::{feed, notes},
    FEED, NOTES,
};
use support::{exact, Scratch};

#[test]
#[ignore = "hourly: full feed CLI walk"]
fn feed_four_rows_engine() {
    let scratch = Scratch::new("feed-rows");
    let app = scratch.0.join("app");
    feed(
        &app,
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/feed"),
    );
    let result = interfaces::run_walk(&app, None, &FEED);
    let _ = exact(&app, &["close"]);
    eprintln!("feed engine four rows: {result:?}");
    assert_eq!(result, Ok(116));
}

#[test]
fn notes_four_rows_engine() {
    let scratch = Scratch::new("notes-rows");
    let app = scratch.0.join("app");
    support::copy_app(&app);
    notes(&app);
    let result = interfaces::run_walk(&app, None, &NOTES);
    let _ = exact(&app, &["close"]);
    eprintln!("notes engine four rows: {result:?}");
    assert_eq!(result, Ok(16));
}

#[derive(Clone, Copy, Debug)]
enum Seed {
    Enclosing,
    LostToken,
    NoSource,
    LiteralToken,
    Keyless,
    WrongStyleRange,
    InheritedAuthored,
    MissingLink,
    WrongLinkName,
    WrongNumericNode,
}

fn seeded(seed: Seed) -> String {
    let scratch = Scratch::new(&format!("rows-{seed:?}"));
    let app = scratch.0.join("app");
    feed(
        &app,
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/feed"),
    );
    let source = std::fs::read_to_string(app.join("app.contract")).unwrap();
    let result = interfaces::walk(&app, None, &FEED, |name, words| {
        let mut e = support::walk::run(&app, name, words)?;
        match (seed, name) {
            (Seed::Enclosing, "lookup inner line") => {
                // The source's root encloses the inner declaration, but did not make it.
                let parent = source.find("column direction=\"ltr\":\n").unwrap();
                let line = source[..parent].bytes().filter(|b| *b == b'\n').count() + 1;
                let position = format!("app.contract:{line}:5");
                let enclosing =
                    support::walk::run(&app, "seed enclosing lookup", &["provenance", &position])?;
                e["result"]["nodes"] = enclosing["result"]["nodes"].clone();
            }
            (Seed::LostToken, "reopen token") => {
                // The real engine presents the edit, then the reopen loses it.
                support::walk::run(
                    &app,
                    "seed lost token",
                    &["set-token", "feed.ink", "--value", "#1d4ed8"],
                )?;
            }
            (Seed::NoSource, "set typed style") => {
                // Leave the real page changed, but undo the source write.
                std::fs::write(app.join("app.contract"), &source).unwrap();
            }
            (Seed::LiteralToken, "inspect origins") => {
                let styles = e["result"]["styles"].as_array_mut().unwrap();
                styles
                    .iter_mut()
                    .find(|s| s["property"] == "text_color")
                    .unwrap()["origin"] = json!({"kind":"literal"});
            }
            (Seed::Keyless, "lookup entry") if words.contains(&"lookup") => {
                // The page's answer before it read row keys: both rows' nodes look alike.
                for node in e["result"]["nodes"].as_array_mut().unwrap() {
                    node["keys"] = json!(null);
                }
            }
            (Seed::WrongStyleRange, "why row-1 opacity") => {
                e["result"]["why"]["style"][0]["origin"]["range"] =
                    json!({"file":"app.contract","start":0,"end":11,"line":1,"col":1});
            }
            (Seed::InheritedAuthored, "why row-1 direction") => {
                e["result"]["why"]["style"][0]["origin"]["kind"] = json!("authored");
            }
            (Seed::WrongNumericNode, "why numeric node") => {
                e["result"]["why"]["style"][0]["node"] = json!(999999);
            }
            (Seed::WrongLinkName, "why row-1 background_color") => {
                let text = e["result"]["text"].as_str().unwrap();
                assert_eq!(text.matches("token feed.base at ").count(), 1);
                e["result"]["text"] =
                    json!(text.replace("token feed.base at ", "token feed.wash at "));
            }
            (Seed::MissingLink, "why row-1 background_color") => {
                e["result"]["why"]["style"][0]["origin"]["links"]
                    .as_array_mut()
                    .unwrap()
                    .pop();
            }
            _ => {}
        }
        Ok(e)
    });
    let _ = exact(&app, &["close"]);
    result.unwrap_err().0
}

use serde_json::json;

#[test]
#[ignore = "hourly: full feed CLI walk"]
fn seeded_lookup_returns_the_enclosing_node_for_an_inner_line() {
    assert_eq!(seeded(Seed::Enclosing), "lookup inner line");
}
#[test]
#[ignore = "hourly: full feed CLI walk"]
fn seeded_token_shows_but_is_lost_on_reopen() {
    assert_eq!(seeded(Seed::LostToken), "token kept on reopen");
}
#[test]
#[ignore = "hourly: full feed CLI walk"]
fn seeded_typed_edit_changes_the_page_but_not_the_source() {
    assert_eq!(seeded(Seed::NoSource), "typed source diff");
}
#[test]
#[ignore = "hourly: full feed CLI walk"]
fn seeded_inspect_reports_a_tokens_value_with_a_literal_origin() {
    assert_eq!(seeded(Seed::LiteralToken), "inspect origins");
}

#[test]
fn seeded_lookup_that_cannot_tell_two_rows_apart() {
    assert_eq!(seeded(Seed::Keyless), "lookup entry");
}

#[test]
fn seeded_walk_surface_refuses_absent_and_duplicate_anchors() {
    for repeat in [0, 2] {
        let scratch = Scratch::new(&format!("anchor-{repeat}"));
        let original = scratch.0.join("original");
        std::fs::create_dir_all(&original).unwrap();
        std::fs::write(
            original.join("app.contract"),
            "    column:\n".repeat(repeat),
        )
        .unwrap();
        let app = scratch.0.join("app");
        assert!(std::panic::catch_unwind(|| feed(&app, &original)).is_err());
    }
}

#[test]
fn seeded_inspection_surfaces_refuse_missing_and_repeated_text_anchors() {
    for repeat in [0, 2] {
        let scratch = Scratch::new(&format!("text-anchor-{repeat}"));
        let original = scratch.0.join("original");
        std::fs::create_dir_all(&original).unwrap();
        let count = "      text `${feed.length}` testId=\"count\"\n";
        std::fs::write(
            original.join("app.contract"),
            format!(
                "component App:\n  view:\n    column:\n{}",
                count.repeat(repeat)
            ),
        )
        .unwrap();
        assert!(std::panic::catch_unwind(|| feed(&scratch.0.join("app"), &original)).is_err());
        std::fs::write(
            original.join("app.contract"),
            "h1 \"Page not found\"\n".repeat(repeat),
        )
        .unwrap();
        assert!(std::panic::catch_unwind(|| notes(&original)).is_err());
    }
}

#[test]
#[ignore = "hourly: full feed CLI walk"]
fn seeded_style_origin_at_another_declaration_is_refused() {
    assert_eq!(seeded(Seed::WrongStyleRange), "why row-1 opacity");
}
#[test]
#[ignore = "hourly: full feed CLI walk"]
fn seeded_inheritance_reported_as_authored_is_refused() {
    assert_eq!(seeded(Seed::InheritedAuthored), "why row-1 direction");
}
#[test]
#[ignore = "hourly: full feed CLI walk"]
fn seeded_token_chain_without_a_link_is_refused() {
    assert_eq!(seeded(Seed::MissingLink), "why row-1 background_color");
}

#[test]
#[ignore = "hourly: full feed CLI walk"]
fn seeded_token_chain_with_the_outer_name_twice_is_refused() {
    assert_eq!(seeded(Seed::WrongLinkName), "why row-1 background_color");
}

#[test]
#[ignore = "hourly: full feed CLI walk"]
fn seeded_numeric_node_at_another_node_is_refused() {
    assert_eq!(
        seeded(Seed::WrongNumericNode),
        "numeric node and test id share a record"
    );
}

fn shared_lookup_app(app: &Path) {
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Badge lookup","app":{"id":"org.exact.fixture.badge-lookup","name":"Badge lookup"}}"#,
    )
    .unwrap();
    std::fs::write(
        app.join("app.contract"),
        r#"use Badge from "./badge.contract"
component App
  view
    column
      text "Other" testId="other"
      Badge(id="a")
      Badge(id="b")
"#,
    )
    .unwrap();
    std::fs::write(
        app.join("badge.contract"),
        "component Badge\n  props\n    id: string\n  view\n    text id testId=id\n",
    )
    .unwrap();
}

#[test]
fn shared_declaration_lookup_reports_both_use_ids() {
    let scratch = Scratch::new("shared-lookup");
    let app = &scratch.0;
    shared_lookup_app(app);
    let opened = exact(app, &["open", "/"]).unwrap();
    let looked_up = exact(app, &["lookup", "badge.contract:5"]).unwrap();
    let zero_column = exact(app, &["lookup", "app.contract:5:0"]).unwrap();
    let zero_line = exact(app, &["lookup", "app.contract:0:1"]).unwrap();
    let closed = exact(app, &["close"]).unwrap();
    assert_eq!(opened["verdict"], "pass", "{opened}");
    assert_eq!(closed["verdict"], "pass", "{closed}");
    assert_eq!(looked_up["verdict"], "pass", "{looked_up}");
    for refusal in [zero_column, zero_line] {
        assert_ne!(refusal["verdict"], "pass", "{refusal}");
        assert_eq!(
            refusal["result"]["checkpoint"],
            looked_up["result"]["checkpoint"]
        );
        assert!(refusal["result"]["nodes"].is_null(), "{refusal}");
    }
    let result = &looked_up["result"];
    assert_eq!(result["declaration"]["file"], "badge.contract");
    assert_eq!(result["sites"].as_array().unwrap().len(), 1);
    let nodes = result["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 2);
    for (node, id) in nodes.iter().zip(["a", "b"]) {
        assert_eq!(node["test_id"], id);
        assert!(node["use_id"].as_u64().is_some());
        assert_eq!(node["site"], result["sites"][0]);
    }
    assert_ne!(nodes[0]["use_id"], nodes[1]["use_id"]);
}

#[test]
#[ignore = "hourly: lookup against a real web publication"]
fn shared_declaration_lookup_finds_both_web_instances() {
    let scratch = Scratch::new("web-shared-lookup");
    let app = &scratch.0;
    shared_lookup_app(app);
    let opened = exact(app, &["open", "web", "/"]).unwrap();
    let looked_up = exact(app, &["lookup", "web", "badge.contract:5"]).unwrap();
    let closed = exact(app, &["close"]).unwrap();
    assert_eq!(opened["verdict"], "pass", "{opened}");
    assert_eq!(closed["verdict"], "pass", "{closed}");
    assert_eq!(looked_up["verdict"], "pass", "{looked_up}");
    let result = &looked_up["result"];
    assert_eq!(result["declaration"]["file"], "badge.contract");
    assert_eq!(result["declaration"]["line"], 5);
    let sites = result["sites"].as_array().unwrap();
    assert_eq!(sites.len(), 2);
    assert_ne!(sites[0], sites[1]);
    let nodes = result["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 2);
    for (node, id) in nodes.iter().zip(["a", "b"]) {
        assert_eq!(node["test_id"], id);
        assert!(sites.contains(&node["site"]));
        assert!(node["node"].is_null());
    }
    assert_ne!(nodes[0]["site"], nodes[1]["site"]);
}

#[test]
fn shared_select_reports_a_use_id_in_the_cli_schema() {
    let scratch = Scratch::new("shared-select");
    let app = &scratch.0;
    shared_lookup_app(app);
    assert_eq!(exact(app, &["open", "/"]).unwrap()["verdict"], "pass");
    let selected = exact(app, &["select", "b"]);
    let looked_up = exact(app, &["lookup", "badge.contract:5"]).unwrap();
    let closed = exact(app, &["close"]).unwrap();
    assert_eq!(closed["verdict"], "pass");
    let selected = selected.unwrap();
    let node = &selected["result"]["selection"]["node"];
    assert_eq!(node["test_id"], "b");
    assert!(node["use_id"].as_u64().is_some());
    assert_eq!(node["use_id"], looked_up["result"]["nodes"][1]["use_id"]);
}

#[cfg(unix)]
#[test]
fn why_names_the_callers_of_a_shared_absent_node() {
    let scratch = Scratch::new("shared-why");
    let source = LINKED_BADGE.replace(
        "    text id testId=id margin-top=w widows=w",
        "    column\n      if id == \"shown\"\n        text id testId=\"hidden\"",
    );
    let app = scratch.0.join("app");
    linked_badges(&app, &scratch.0.join("package"), LINKED_BADGE_APP, &source);
    let app = &app;
    assert_eq!(exact(app, &["open", "/"]).unwrap()["verdict"], "pass");
    let why = exact(app, &["why", "hidden"]).unwrap();
    let closed = exact(app, &["close"]).unwrap();
    assert_eq!(closed["verdict"], "pass");
    let declarations = why["result"]["why"]["absent"]["declarations"]
        .as_array()
        .unwrap();
    assert_eq!(declarations.len(), 2);
    for (i, declaration) in declarations.iter().enumerate() {
        assert_eq!(declaration["declared"], "badges/index.contract:8:9");
        assert_eq!(declaration["at"], "badges/index.contract:7:7");
        assert_eq!(declaration["now"], "false");
        assert_eq!(declaration["use_id"], i);
        assert_eq!(declaration["caller"]["file"], "app.contract");
        let text = std::fs::read_to_string(app.join("app.contract")).unwrap();
        let start = declaration["caller"]["start"].as_u64().unwrap() as usize;
        let end = declaration["caller"]["end"].as_u64().unwrap() as usize;
        let id = ["a", "b"][i];
        assert_eq!(&text[start..end], format!("Badge(id={id:?}, w=1)"));
    }
}

#[cfg(unix)]
#[test]
fn why_reads_use_the_linked_packages_public_name() {
    let scratch = Scratch::new("linked-why");
    let app = scratch.0.join("app");
    let package = scratch.0.join("package");
    let source = r#"component Panel
  state show = false
  view
    column
      if show
        Badge(id="b")
component Badge
  props
    id: string
  view
    text id testId=id
"#;
    let entry = "use Panel from \"badges\"\ncomponent App\n  view\n    column\n      Panel()\n";
    linked_badges(&app, &package, entry, source);
    let package = package.canonicalize().unwrap();
    assert_eq!(exact(&app, &["open", "/"]).unwrap()["verdict"], "pass");
    let why = exact(&app, &["why", "b"]).unwrap();
    assert_eq!(exact(&app, &["close"]).unwrap()["verdict"], "pass");
    assert_eq!(why["verdict"], "pass", "{why}");
    let declaration = &why["result"]["why"]["absent"]["declarations"][0];
    assert_eq!(
        declaration["reads"][0]["declared"], "badges/index.contract:2:3",
        "{why}"
    );
    assert!(
        !why.to_string().contains(package.to_str().unwrap()),
        "{why}"
    );
}

#[cfg(unix)]
#[test]
fn hostless_line_lookup_reads_the_mounted_linked_source_snapshot() {
    let scratch = Scratch::new("linked-lookup");
    let app = scratch.0.join("app");
    let linked = linked_badges(
        &app,
        &scratch.0.join("package"),
        LINKED_BADGE_APP,
        LINKED_BADGE,
    );
    assert_eq!(exact(&app, &["open", "/"]).unwrap()["verdict"], "pass");
    std::fs::write(linked, [0xff]).unwrap();
    let lookup = exact(&app, &["lookup", "badges/index.contract:6"]).unwrap();
    assert_eq!(exact(&app, &["close"]).unwrap()["verdict"], "pass");
    assert_eq!(lookup["verdict"], "pass", "{lookup}");
    assert_eq!(
        lookup["result"]["declaration"]["file"], "badges/index.contract",
        "{lookup}"
    );
    assert_eq!(lookup["result"]["declaration"]["line"], 6, "{lookup}");
    assert_eq!(lookup["result"]["declaration"]["col"], 5, "{lookup}");
    let nodes = lookup["result"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 2, "{lookup}");
    assert_eq!(nodes[0]["test_id"], "a", "{lookup}");
    assert_eq!(nodes[1]["test_id"], "b", "{lookup}");
}

#[test]
#[ignore = "hourly: lookup against a real web publication"]
fn web_lookup_does_not_use_site_numbers_from_unpublished_source() {
    let scratch = Scratch::new("web-stale-lookup");
    let app = &scratch.0;
    shared_lookup_app(app);
    assert_eq!(
        exact(app, &["open", "web", "/"]).unwrap()["verdict"],
        "pass"
    );
    let entry = app.join("app.contract");
    let mounted = std::fs::read_to_string(&entry).unwrap();
    let changed = mounted.replace(
        "      Badge(id=\"a\")",
        "      text \"New\" testId=\"new\"\n      Badge(id=\"a\")",
    );
    let line = changed
        .lines()
        .position(|line| line.contains("testId=\"new\""))
        .unwrap()
        + 1;
    std::fs::write(&entry, changed).unwrap();
    let lookup = exact(app, &["lookup", "web", &format!("app.contract:{line}:7")]);
    let shown = exact(app, &["show", "web", "a"]).unwrap();
    let closed = exact(app, &["close"]).unwrap();
    assert_eq!(closed["verdict"], "pass");
    assert_eq!(shown["result"]["texts"], serde_json::json!(["a"]));
    let lookup = lookup.unwrap();
    assert_ne!(lookup["verdict"], "pass", "{lookup}");
    assert!(
        lookup["findings"].to_string().contains("reopen"),
        "{lookup}"
    );
}

#[cfg(unix)]
fn linked_badges(app: &Path, package: &Path, entry: &str, linked: &str) -> std::path::PathBuf {
    std::fs::create_dir_all(app.join("node_modules")).unwrap();
    std::fs::create_dir(package).unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Linked badges","app":{"id":"org.exact.fixture.linked-badges","name":"Linked badges"}}"#,
    )
    .unwrap();
    std::fs::write(
        package.join("package.json"),
        r#"{"name":"badges","version":"1.0.0"}"#,
    )
    .unwrap();
    std::fs::write(package.join("badges.forma"), "forma badges\n").unwrap();
    std::os::unix::fs::symlink(package, app.join("node_modules/badges")).unwrap();
    let package_entry = package.join("index.contract");
    std::fs::write(app.join("app.contract"), entry).unwrap();
    std::fs::write(&package_entry, linked).unwrap();
    package_entry
}

#[cfg(unix)]
const LINKED_BADGE_APP: &str = r#"use Badge from "badges"
component App
  view
    column
      Badge(id="a", w=1)
      Badge(id="b", w=1)
"#;

#[cfg(unix)]
const LINKED_BADGE: &str = r#"component Badge
  props
    id: string
    w: number
  view
    text id testId=id margin-top=w widows=w
"#;

#[cfg(unix)]
#[test]
#[ignore = "hourly: checked edit against a real web publication"]
fn refused_web_edit_names_the_linked_declaration_without_exposing_its_path() {
    let scratch = Scratch::new("web-linked-style");
    let entry = LINKED_BADGE_APP;
    let linked = LINKED_BADGE;
    let app = scratch.0.join("app");
    let package_entry = linked_badges(&app, &app.join("package"), entry, linked);
    let opened = exact(&app, &["open", "web", "/"]).unwrap();
    assert_eq!(opened["verdict"], "pass", "{opened}");
    let refused = exact(
        &app,
        &[
            "set-style",
            "web",
            "b",
            "--property",
            "margin-top",
            "--value",
            "0",
        ],
    )
    .unwrap();
    let shown = exact(&app, &["show", "web", "b"]).unwrap();
    let closed = exact(&app, &["close"]).unwrap();
    assert_eq!(closed["verdict"], "pass");
    assert_eq!(shown["result"]["texts"], serde_json::json!(["b"]));
    assert_ne!(refused["verdict"], "pass", "{refused}");
    let diagnostics = refused["findings"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(
            |d| d["message"].as_str().is_some_and(|s| s.contains("widows"))
                && d["range"]["file"] == "badges/index.contract"
        ),
        "{refused}"
    );
    assert!(
        !refused.to_string().contains(scratch.0.to_str().unwrap()),
        "{refused}"
    );
    assert_eq!(
        refused["result"]["checkpoint"],
        opened["result"]["checkpoint"]
    );
    assert_eq!(
        std::fs::read_to_string(app.join("app.contract")).unwrap(),
        entry
    );
    assert_eq!(std::fs::read_to_string(package_entry).unwrap(), linked);
}

#[cfg(unix)]
#[test]
#[ignore = "hourly: lookup against a real web publication"]
fn web_lookup_compile_refusal_uses_the_linked_packages_public_name() {
    let scratch = Scratch::new("web-linked-lookup");
    let app = scratch.0.join("app");
    let package = app.join("package");
    linked_badges(&app, &package, LINKED_BADGE_APP, LINKED_BADGE);
    let manifest = r#"{"name":"badges","version":"1.0.0","forma":"theme.forma"}"#;
    std::fs::write(package.join("package.json"), manifest).unwrap();
    std::fs::rename(package.join("badges.forma"), package.join("theme.forma")).unwrap();
    let opened = exact(&app, &["open", "web", "/"]).unwrap();
    assert_eq!(opened["verdict"], "pass", "{opened}");
    let control = exact(&app, &["lookup", "web", "badges/index.contract:6"]).unwrap();
    let dir = exact_session::default_dir(&app).unwrap();
    let hostless = exact_session::client::Client::connect(&dir).unwrap();
    hostless.call(exact_session::api::Op::Url).unwrap();
    assert_ne!(control["result"]["checkpoint"], hostless.checkpoint());
    drop(hostless);
    let bad = LINKED_BADGE_APP.replace("Badge(id=\"b\", w=1)", "Badge(id=\"b\", w=0)");
    assert_ne!(bad, LINKED_BADGE_APP);
    std::fs::write(app.join("app.contract"), bad).unwrap();
    let refusal = exact(&app, &["lookup", "web", "badges/index.contract:6"]).unwrap();
    std::fs::write(app.join("app.contract"), LINKED_BADGE_APP).unwrap();
    // The static publication takes its initial inputs from inside the app.
    let external = scratch.0.join("package");
    std::fs::rename(&package, &external).unwrap();
    let link = app.join("node_modules/badges");
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&external, &link).unwrap();
    let design = external.join("theme.forma");
    let design_text = std::fs::read_to_string(&design).unwrap();
    std::fs::remove_file(&design).unwrap();
    let os_error = std::fs::read(&design).unwrap_err().to_string();
    let design_refusal = exact(&app, &["lookup", "web", "badges/index.contract:6"]).unwrap();
    std::fs::write(design, design_text).unwrap();
    let child = external.join("child.contract");
    std::fs::write(&child, "component Child\n  view\n    text \"Child\"\n").unwrap();
    std::fs::write(
        external.join("index.contract"),
        format!("use Child from \"./child.contract\"\n{LINKED_BADGE}"),
    )
    .unwrap();
    std::fs::remove_file(child).unwrap();
    let missing = exact(&app, &["lookup", "web", "badges/index.contract:6"]).unwrap();
    std::fs::write(external.join("index.contract"), [0xff]).unwrap();
    let external = external.canonicalize().unwrap();
    let unreadable = exact(&app, &["lookup", "web", "badges/index.contract:6"]).unwrap();
    let exported = r#"{"name":"badges","version":"1.0.0","forma":"theme.forma","exports":{".":"./exact.json"}}"#;
    std::fs::write(external.join("package.json"), exported).unwrap();
    std::fs::write(external.join("exact.json"), "{").unwrap();
    let declaration = exact(&app, &["lookup", "web", "badges/index.contract:6"]).unwrap();
    std::fs::write(external.join("package.json"), "{").unwrap();
    let manifest = exact(&app, &["lookup", "web", "badges/index.contract:6"]).unwrap();
    assert_ne!(declaration["verdict"], "pass", "{declaration}");
    assert_eq!(
        declaration["result"]["checkpoint"],
        control["result"]["checkpoint"]
    );
    let finding = declaration["findings"][0]["message"].as_str().unwrap();
    assert!(
        finding.contains("contract-use-declaration")
            && finding.contains("badges/exact.json: not JSON"),
        "{declaration}"
    );
    assert!(
        !declaration.to_string().contains(external.to_str().unwrap()),
        "{declaration}"
    );
    assert_ne!(design_refusal["verdict"], "pass", "{design_refusal}");
    assert_eq!(
        design_refusal["result"]["checkpoint"],
        control["result"]["checkpoint"]
    );
    assert!(
        !design_refusal
            .to_string()
            .contains(external.to_str().unwrap()),
        "{design_refusal}"
    );
    let finding = design_refusal["findings"][0]["message"].as_str().unwrap();
    assert!(
        finding.contains("forma-unreadable")
            && finding.contains("badges/theme.forma")
            && finding.contains(&os_error),
        "{design_refusal}"
    );
    assert_ne!(manifest["verdict"], "pass", "{manifest}");
    assert_eq!(
        manifest["result"]["checkpoint"],
        control["result"]["checkpoint"]
    );
    let finding = manifest["findings"][0]["message"].as_str().unwrap();
    assert!(
        finding.contains("badges/package.json: not JSON"),
        "{manifest}"
    );
    assert!(
        !manifest.to_string().contains(external.to_str().unwrap()),
        "{manifest}"
    );
    assert_eq!(exact(&app, &["close"]).unwrap()["verdict"], "pass");
    assert_ne!(missing["verdict"], "pass", "{missing}");
    assert_eq!(
        missing["result"]["checkpoint"], control["result"]["checkpoint"],
        "{missing}"
    );
    let findings = missing["findings"].to_string();
    assert!(
        findings.contains("contract-use-unreadable")
            && findings.contains("badges/index.contract")
            && findings.contains("./child.contract"),
        "{missing}"
    );
    assert!(
        !missing.to_string().contains(external.to_str().unwrap()),
        "{missing}"
    );
    assert_eq!(
        control["result"]["nodes"].as_array().unwrap().len(),
        2,
        "{control}"
    );
    assert_ne!(refusal["verdict"], "pass", "{refusal}");
    assert_eq!(
        refusal["result"]["checkpoint"], control["result"]["checkpoint"],
        "{refusal}"
    );
    let findings = refusal["findings"].to_string();
    assert!(
        findings.contains("widows") && findings.contains("badges/index.contract:6"),
        "{refusal}"
    );
    assert!(
        !refusal.to_string().contains(scratch.0.to_str().unwrap()),
        "{refusal}"
    );
    assert_ne!(unreadable["verdict"], "pass", "{unreadable}");
    let findings = unreadable["findings"].to_string();
    assert!(
        findings.contains("contract-use-unreadable") && findings.contains("badges/index.contract"),
        "{unreadable}"
    );
    assert!(
        !unreadable.to_string().contains(external.to_str().unwrap()),
        "{unreadable}"
    );
    assert_eq!(
        unreadable["result"]["checkpoint"], control["result"]["checkpoint"],
        "{unreadable}"
    );
}

#[cfg(unix)]
#[test]
fn inspect_reports_a_linked_badges_literal_style_and_caller() {
    let scratch = Scratch::new("linked-inspect");
    let source = LINKED_BADGE.replace("margin-top=w widows=w", "color=\"red\"");
    let app = scratch.0.join("app");
    linked_badges(&app, &scratch.0.join("package"), LINKED_BADGE_APP, &source);
    assert_eq!(exact(&app, &["open", "/"]).unwrap()["verdict"], "pass");
    let inspect = exact(&app, &["inspect", "b"]);
    assert_eq!(exact(&app, &["close"]).unwrap()["verdict"], "pass");
    let inspect = inspect.unwrap();
    assert_eq!(inspect["verdict"], "pass", "{inspect}");
    let result = &inspect["result"];
    assert_eq!(
        result["place"]["file"], "badges/index.contract",
        "{inspect}"
    );
    assert_eq!(result["instance"]["file"], "app.contract", "{inspect}");
    assert_eq!(result["instance"]["line"], 6, "{inspect}");
    let style = &result["styles"][0];
    assert_eq!(style["property"], "text_color", "{inspect}");
    assert_eq!(style["origin"]["kind"], "literal", "{inspect}");
    assert_eq!(
        style["origin"]["place"]["file"], "badges/index.contract",
        "{inspect}"
    );
    assert_eq!(style["origin"]["place"]["line"], 6, "{inspect}");
}

#[test]
fn inspect_distinguishes_inline_calls_in_each_shared_instance() {
    let scratch = Scratch::new("inspect-inline");
    let app = &scratch.0;
    std::fs::write(
        app.join("app.json"),
        r#"{"app":{"id":"org.exact.calls","name":"Calls"}}"#,
    )
    .unwrap();
    std::fs::write(
        app.join("app.contract"),
        r#"component App:
  view:
    column:
      Card(title="one")
      Card(title="two")

component Card:
  props:
    title: string
  view:
    column:
      Head(label=title)
      Head(label=`second-${title}`)

component Head:
  props:
    label: string
  view:
    text label testId=label role="heading" aria-level=2
"#,
    )
    .unwrap();
    assert_eq!(exact(app, &["open", "/"]).unwrap()["verdict"], "pass");
    let ids = ["one", "second-one", "two", "second-two"];
    let inspected = ids.map(|id| exact(app, &["inspect", id]));
    let sites = ids.map(|id| exact(app, &["provenance", id]));
    let declaration = exact(app, &["provenance", "app.contract:19:6"]);
    assert_eq!(exact(app, &["close"]).unwrap()["verdict"], "pass");
    let declaration = declaration.unwrap();
    let expanded = declaration["result"]["nodes"].as_array().unwrap();
    assert_eq!(expanded.len(), 2);
    for (reply, expected) in sites.into_iter().zip(expanded.iter().cycle()) {
        let reply = reply.unwrap();
        assert_eq!(
            reply["result"]["nodes"],
            serde_json::json!([expected]),
            "{reply}"
        );
    }
    for (reply, (inner, outer)) in inspected
        .into_iter()
        .zip([(12, 4), (13, 4), (12, 5), (13, 5)])
    {
        let reply = reply.unwrap();
        let node = &reply["result"];
        assert_eq!(node["place"]["line"], 19, "{reply}");
        assert_eq!(node["component"], "Head", "{reply}");
        assert_eq!(node["chain"].as_array().unwrap().len(), 1);
        let call = &node["chain"][0];
        assert_eq!(call["component"], "Card");
        assert_eq!(call["file"], "app.contract");
        assert_eq!(call["line"], inner);
        assert_eq!(node["instance"]["line"], outer);
    }
}
