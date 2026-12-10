use super::stage_file::stage_text;
use super::*;
use std::fs;

#[test]
fn seeded_duplicate_literal_test_id_is_ambiguous() {
    let text = "component App\n  view\n    column\n      text \"First\" testId=\"target\" opacity=1\n      text \"Second\" testId=\"target\" opacity=1\n";
    let result = apply(text, "target", "opacity", "0.5");
    assert!(
        matches!(&result, Err(Refusal::Target(message)) if message.contains("ambiguous")),
        "{result:?}"
    );
}
#[test]
fn seeded_two_literal_inverses_restore_each_saved_preimage() {
    let original = "component App\r\n  view\r\n    column testId=\"target\" gap=8.0\r\n      text \"A\"\r\n      text \"B\"\r\n";
    let set = |text: &str, value: &str| apply(text, "target", "gap", value).unwrap().0;
    let first = set(original, "16.00");
    let second = set(&first, "24");
    let undo_second = set(&second, "16.00");
    let undo_first = set(&undo_second, "8.0");
    assert_eq!(undo_second, first);
    assert_eq!(undo_first, original);
    assert!(first.contains("gap=16.00\r\n"));
    assert!(set(original, "+.5").contains("gap=0.5\r\n"));
}

#[test]
fn insertion_and_replacement_preserve_the_authored_header() {
    let before = "component App\r\n  view\r\n    text \"é\" testId=\"target\" // comment\r\n";
    let expected = |value: &str| {
        format!(
        "component App\r\n  view\r\n    text \"é\" testId=\"target\" font-size=\"{value}\" // comment\r\n"
    )
    };
    let (inserted, diff) = apply(before, "target", "font-size", "20px").unwrap();
    assert_eq!(inserted, expected("20px"));
    assert_eq!(diff.len(), 2);
    let (replaced, _) = apply(&inserted, "target", "font-size", "21px").unwrap();
    assert_eq!(replaced, expected("21px"));
    let formatted = contract_syntax::fmt::format(&replaced).unwrap();
    assert!(contract_syntax::parse(&formatted).is_ok());
}

#[test]
fn typed_values_refuse_wrong_kinds() {
    let before =
        "component App\n  view\n    text \"A\" testId=\"target\" color=\"control.accent\"\n";
    for (property, value) in [
        ("opacity", "20px"),
        ("box-shadow", "2px malformed"),
        ("color", "control.accent"),
    ] {
        let refused = apply(before, "target", property, value).unwrap_err();
        assert!(matches!(&refused, Refusal::Type(message) if message.contains(property)));
    }
}

#[test]
fn seeded_insertions_stay_on_the_authored_element() {
    use contract_syntax::{Expr, Node};
    let cases = [
        ("heading", "h1 testId=\"target\"\n      text \"Child\""),
        ("list", "list testId=\"target\"\n      text \"Child\""),
        ("link", "link \"/\" testId=\"target\"\n      text \"Child\""),
        (
            "button",
            "button \"Label\" testId=\"target\"\n      text \"Child\"",
        ),
        (
            "slot fill",
            "Shell()\n      h2 testId=\"target\"\n        text \"Child\"",
        ),
        (
            "comment",
            "column testId=\"target\" // keep\n      text \"Child\"",
        ),
        (
            "continued",
            "column\n      testId=\"target\"\n      gap=8\n      text \"Child\"",
        ),
        (
            "attribute-free neighbor",
            "column\n      text \"Child\" testId=\"target\"",
        ),
    ];
    let mut failures = Vec::new();
    for (label, body) in cases {
        let before = format!("component App\n  view\n    {body}\n");
        let after = apply(&before, "target", "opacity", "0.5").unwrap().0;
        let anchor = if label == "continued" {
            "gap=8"
        } else {
            "testId=\"target\""
        };
        assert_eq!(before.matches(anchor).count(), 1, "{label}");
        assert_eq!(
            after,
            before.replacen(anchor, &format!("{anchor} opacity=0.5"), 1),
            "{label} changes only the selected header"
        );
        let file = contract_syntax::parse(&after).unwrap();
        let mut edits = 0;
        for node in Node::walk(&file.components[0].view) {
            if let Node::Element { attrs, .. } = node {
                let target = attrs.iter().any(|attr| matches!(&attr.value, Expr::Str(id, _) if attr.name == "testId" && id == "target"));
                let opacity = attrs.iter().find(|attr| attr.name == "opacity");
                edits += usize::from(opacity.is_some());
                if target != opacity.is_some()
                    || opacity.is_some_and(|attr| !matches!(attr.value, Expr::Number(0.5, _)))
                {
                    failures.push(label);
                }
            }
        }
        assert_eq!(edits, 1, "{label}");
    }
    assert!(
        failures.is_empty(),
        "opacity landed on the wrong element in {failures:?}"
    );
}

#[test]
fn seeded_candidate_with_the_right_property_on_the_wrong_node_refuses() {
    let before =
        "component App\n  view\n    h1 testId=\"target\" opacity=1\n      text \"Child\"\n";
    let after = "component App\n  view\n    h1 testId=\"target\" opacity=0.5\n      text \"Child\" opacity=0.5\n";
    let mut file = contract_syntax::parse(before).unwrap();
    let head = file.components[0].view[0].span();
    assert!(!same_except_property(
        &mut file,
        after,
        head,
        "opacity",
        Some("0.5")
    ));
}

#[test]
fn an_attribute_free_header_ends_before_its_children() {
    let text = "component App\n  view\n    column // keep\n      text \"Child\"\n";
    let file = contract_syntax::parse(text).unwrap();
    let head = file.components[0].view[0].span();
    assert_eq!(
        header_end(text, head, head.line),
        Some(contract_syntax::Span::point(3, 11))
    );
}

#[test]
fn compile_refusal_names_the_unreadable_source_and_its_repair() {
    let path = std::env::temp_dir().join(format!(
        "exact-edit-missing-{}.contract",
        std::process::id()
    ));
    let error = contract::compile_path(&path).unwrap_err();
    let refusal = compile_refusal(error, path.parent().unwrap(), None);
    let refusal = refusal.message();
    assert!(
        refusal.contains(path.file_name().unwrap().to_str().unwrap()),
        "{refusal}"
    );
    assert!(
        !refusal.contains(path.parent().unwrap().to_str().unwrap()),
        "{refusal}"
    );
    assert!(
        !refusal.contains("give a value the property takes"),
        "{refusal}"
    );
    assert!(refusal.contains("Restore"), "{refusal}");
}

#[test]
fn compile_refusal_names_the_missing_import_not_its_importer() {
    let app = WriterApp::new("missing-import");
    // A bare package whose manifest exports a file it does not hold.
    let package = app.0.join("node_modules/badges");
    std::fs::create_dir_all(&package).unwrap();
    let manifest = r#"{"name":"badges","version":"1.0.0","exports":{".":"./child.contract"}}"#;
    std::fs::write(package.join("package.json"), manifest).unwrap();
    for (spec, target) in [
        ("./child.contract", "child.contract"),
        ("badges", "badges/child.contract"),
    ] {
        let entry = app.write(&format!(
            "use Child from \"{spec}\"\ncomponent App\n  view\n    Child()\n"
        ));
        let error = contract::compile_path(&entry).unwrap_err();
        assert_eq!(error.id, "contract-use-unreadable", "{error}");
        let related: Vec<_> = error.related.iter().map(|r| r.file.as_deref()).collect();
        assert_eq!(related, [Some(Path::new(target))], "{spec}");
        for host in [None, Some("web")] {
            let refusal = compile_refusal(error.clone(), &app.0, host);
            let refusal = refusal.message();
            assert!(refusal.contains(&format!(" {target}:")), "{refusal}");
            assert!(!refusal.contains("app.contract"), "{refusal}");
            assert!(!refusal.contains(app.0.to_str().unwrap()), "{refusal}");
        }
    }
    // An example app inside the package it imports: the missing export is
    // still named by the package, not by the importing file.
    let example = package.join("example");
    std::fs::create_dir_all(&example).unwrap();
    let entry = example.join("app.contract");
    let source = "use Child from \"badges\"\ncomponent App\n  view\n    Child()\n";
    std::fs::write(&entry, source).unwrap();
    let error = contract::compile_path(&entry).unwrap_err();
    assert_eq!(error.id, "contract-use-unreadable", "{error}");
    let related: Vec<_> = error.related.iter().map(|r| r.file.as_deref()).collect();
    assert_eq!(related, [Some(Path::new("badges/child.contract"))]);
    for host in [None, Some("web")] {
        let refusal = compile_refusal(error.clone(), &example, host);
        let refusal = refusal.message();
        assert!(refusal.contains(" badges/child.contract:"), "{refusal}");
        assert!(!refusal.contains("app.contract"), "{refusal}");
        assert!(!refusal.contains(app.0.to_str().unwrap()), "{refusal}");
    }
}

#[test]
fn compile_refusal_keeps_the_compilers_repair() {
    let error =
        contract::compile("component App\n  view\n    text \"A\" opacity=\"20px\"\n").unwrap_err();
    let message = error.message.clone();
    let refusal = compile_refusal(error, Path::new("."), None);
    assert_eq!(
        refusal.message(),
        format!("the edited app does not compile: {message}")
    );

    let app = std::env::temp_dir().join(format!("exact-edit-companion-{}", std::process::id()));
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(
        app.join("app.contract"),
        "component App\n  view\n    view testId=\"x\" position=\"absolute\" wrap-flow=\"both\"\n",
    )
    .unwrap();
    let removed = check(&app, "x", "position", StyleChange::Remove);
    std::fs::remove_dir_all(app).unwrap();
    let refusal = removed.unwrap_err();
    assert!(
        refusal
            .message()
            .contains("`wrap-flow: both` requires `position: absolute`"),
        "{refusal:?}"
    );
    assert!(!refusal
        .message()
        .contains("give a value the property takes"));

    let error = contract::compile("component App\n  view\n    view flex-basis=\"max-content\"\n")
        .unwrap_err();
    assert_eq!(error.id, "lower-flex-basis", "{error}");
    let message = error.message.clone();
    let refusal = compile_refusal(error, Path::new("."), None);
    assert_eq!(
        refusal.message(),
        format!("the edited app does not compile: {message}")
    );
}

#[test]
fn seeded_style_lookup_resolves_the_source_graph() {
    let app = std::env::temp_dir().join(format!("exact-writer-graph-{}", std::process::id()));
    std::fs::create_dir(&app).unwrap();
    struct Remove(PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
    let _remove = Remove(app.clone());
    let entry = app.join("app.contract");
    let imported = app.join("badge.contract");
    let badge = "component Badge\n  view\n    text \"Imported\" testId=\"x\"\n";
    std::fs::write(&imported, badge).unwrap();
    let imported_twice = "use Badge from \"./badge.contract\"\ncomponent App\n  view\n    column\n      Badge()\n      Badge()\n";
    std::fs::write(&entry, imported_twice).unwrap();
    let unique = (|| {
        let edit = locate_in(&app, "x", "opacity", "0.5", &[])?;
        mapped(&edit).map_err(|error| compile_refusal(error, &app, None))?;
        assert_eq!(edit.path, imported.canonicalize().unwrap());
        assert_eq!(edit.before, badge);
        let staged = stage(&edit).unwrap();
        assert_eq!(std::fs::read_to_string(&imported).unwrap(), badge);
        drop(staged);
        assert_eq!(std::fs::read_to_string(&imported).unwrap(), badge);
        commit(&edit).unwrap();
        assert_eq!(std::fs::read_to_string(&entry).unwrap(), imported_twice);
        assert_eq!(
            std::fs::read_to_string(&imported).unwrap(),
            badge.replace("testId=\"x\"", "testId=\"x\" opacity=0.5")
        );
        Ok::<_, Refusal>(())
    })();
    let collision = "use Badge from \"./badge.contract\"\ncomponent App\n  state local = false\n  view\n    column\n      if local\n        text \"Local\" testId=\"x\"\n      else\n        Badge()\n";
    std::fs::write(&entry, collision).unwrap();
    let ambiguous = check(&app, "x", "opacity", "0.5");
    let expression =
        "component App\n  state nodeId = \"x\"\n  view\n    text \"Expression\" testId=nodeId\n";
    std::fs::write(&entry, expression).unwrap();
    let computed = check(&app, "x", "opacity", "0.5");
    assert!(
        unique.is_ok()
            && matches!(&ambiguous, Err(Refusal::Target(message)) if message.contains("ambiguous") && message.contains("app.contract:7") && message.contains("badge.contract:3"))
            && matches!(&computed, Err(Refusal::Target(message)) if message.contains("not literal") && message.contains("app.contract:4")),
        "unique: {unique:?}, collision: {ambiguous:?}, expression: {computed:?}"
    );
}

#[test]
fn compiled_scale_and_dial_readers_survive_refused_edits() {
    let app = std::env::temp_dir().join(format!("exact-writer-bound-{}", std::process::id()));
    std::fs::create_dir(&app).unwrap();
    struct Remove(PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
    let _remove = Remove(app.clone());
    let source = "component App\n  view\n    column testId=\"scale\" padding=\"space.md\"\n      text \"Label\" testId=\"dial\" color=\"ink\"\n";
    let design = "forma bound\ndials\n  accent: color = #111111\ntheme\n  ink = accent\n  space.md: length = 12px\n";
    let entry = app.join("app.contract");
    let forma = app.join("app.forma");
    std::fs::write(&entry, source).unwrap();
    std::fs::write(&forma, design).unwrap();
    contract::compile_path(&entry).unwrap();
    for (target, property, binding, value) in [
        ("scale", "padding", "space.md", "16"),
        ("dial", "color", "ink", "#223344"),
    ] {
        let reason = check(&app, target, property, value).unwrap_err();
        assert!(
            matches!(&reason, Refusal::Target(message) if message.contains(binding)),
            "{reason:?}"
        );
    }
    assert_eq!(std::fs::read_to_string(entry).unwrap(), source);
    assert_eq!(std::fs::read_to_string(forma).unwrap(), design);
}

#[test]
fn seeded_compiler_readers_cannot_be_replaced_as_literals() {
    let app = std::env::temp_dir().join(format!("exact-writer-origins-{}", std::process::id()));
    fs::create_dir(&app).unwrap();
    struct Remove(PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    let _remove = Remove(app.clone());
    fs::write(
        app.join("app.forma"),
        "forma origins\ndials\n  tone: color = #111111\ntheme\n  pad: length = 12px\n  space.md: length = 12px\n  ink = tone\n",
    )
    .unwrap();
    let mut failures = Vec::new();
    for (property, authored, next, bound) in [
        ("color", "\"black\"", "#222222", false),
        ("color", "\"-exact-secondary-label\"", "#222222", true),
        ("color", "\"ink\"", "#222222", true),
        ("color", "\"#111111\"", "#222222", false),
        ("width", "\"var(--pad)\"", "24", true),
        (
            "width",
            "\"var(--pad, env(safe-area-inset-top, 0px))\"",
            "24",
            true,
        ),
        ("width", "\"env(safe-area-inset-top, 0px)\"", "24", false),
        ("width", "\"space.md\"", "24", true),
        ("width", "\"16px\"", "24", false),
        ("width", "inset", "24", true),
        ("width", "(compact ? 8 : 16)", "24", true),
        ("width", "base", "24", true),
        ("opacity", "1", "0.5", false),
        ("background-color", "\"#111111\"", "#222222", false),
        (
            "box-shadow",
            "\"0 1px 2px #111111\"",
            "0 2px 4px #222222",
            false,
        ),
        (
            "text-shadow",
            "\"0 1px 2px #111111\"",
            "0 2px 4px #222222",
            false,
        ),
    ] {
        let source = format!(
            "component App\n  view\n    Tile(inset=8)\ncomponent Tile\n  props\n    inset: number\n  state compact = false\n  state base = 8\n  view\n    text \"Label\" testId=\"target\" {property}={authored}\n"
        );
        let entry = app.join("app.contract");
        fs::write(&entry, &source).unwrap();
        if let Err(error) = contract::compile_path(&entry) {
            failures.push(format!("{authored} fixture did not compile: {error}"));
            continue;
        }
        let result = check(&app, "target", property, next);
        if !(if bound {
            matches!(&result, Err(Refusal::Target(message)) if message.contains("binds"))
        } else {
            result.is_ok()
        }) {
            failures.push(format!("{property}={authored}: {result:?}"));
        }
        assert_eq!(fs::read_to_string(entry).unwrap(), source);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn compiler_refuses_css_spelled_design_names_before_the_writer() {
    let app = std::env::temp_dir().join(format!("exact-writer-reserved-{}", std::process::id()));
    fs::create_dir(&app).unwrap();
    struct Remove(PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    let _remove = Remove(app.clone());
    for (name, property, definition, replacement) in [
        ("red", "color", "#111111", "#222222"),
        ("16px", "width", "12px", "24"),
    ] {
        let source =
            format!("component App\n  view\n    text \"Hi\" testId=\"t\" {property}=\"{name}\"\n");
        let entry = app.join("app.contract");
        fs::write(&entry, &source).unwrap();
        let ty = if property == "width" { ": length" } else { "" };
        fs::write(
            app.join("app.forma"),
            format!("forma reserved\ntheme\n  {name}{ty} = {definition}\n"),
        )
        .unwrap();
        let error = contract::compile_path(&entry).expect_err(name);
        assert!(error.id.contains("forma"), "{name}: {error}");
        let observed = check(&app, "t", property, replacement).unwrap_err();
        assert!(
            matches!(observed, Refusal::Compile(message) if message.contains(&error.message)),
            "{name}: {error}"
        );
        assert_eq!(fs::read_to_string(entry).unwrap(), source);
    }
}

#[test]
fn seeded_css_keyword_can_name_a_length_token() {
    let app = std::env::temp_dir().join(format!("exact-writer-keyword-{}", std::process::id()));
    fs::create_dir(&app).unwrap();
    struct Remove(PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    let _remove = Remove(app.clone());
    let entry = app.join("app.contract");
    let source = "component App\n  view\n    text \"Hi\" testId=\"t\" width=\"auto\"\n";
    fs::write(&entry, source).unwrap();
    fs::write(
        app.join("app.forma"),
        "forma keyword\ntheme\n  auto: length = 12px\n",
    )
    .unwrap();
    let plan = contract::compile_path(&entry).unwrap();
    assert!(plan
        .theme
        .iter()
        .any(|token| plan.str(token.name) == "auto"));
    let result = check(&app, "t", "width", "24");
    assert!(
        matches!(&result, Err(Refusal::Target(message)) if message.contains("auto")),
        "{result:?}"
    );
    assert_eq!(fs::read_to_string(entry).unwrap(), source);
}

struct WriterApp(PathBuf);

impl WriterApp {
    fn new(case: &str) -> Self {
        let path = std::env::temp_dir().join(format!("exact-writer-{case}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn write(&self, source: &str) -> PathBuf {
        let entry = self.0.join("app.contract");
        fs::write(&entry, source).unwrap();
        entry
    }
}

impl Drop for WriterApp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn seeded_computed_test_ids_refuse_only_possible_collisions() {
    let app = WriterApp::new("test-ids");
    let base = |declarations: &str, rows: &str, definitions: &str| {
        format!(
            "component App\n{declarations}  view\n    column\n      text \"Save\" testId=\"save\"\n{rows}{definitions}"
        )
    };
    let row = |expr: &str| format!("      text \"Row\" testId={expr}\n");
    let child =
        "component Item\n  props\n    rowId: string\n  view\n    text \"Row\" testId=rowId\n";
    let cases = [
        ("constant concat", base("", &row("(\"other\" + \"-row\")"), ""), None),
        ("constant collision", base("", &row("(\"sa\" + \"ve\")"), ""), Some(5)),
        ("immutable state", base("  state rowId = \"other\"\n", &row("rowId"), ""), None),
        ("immutable collision", base("  state rowId = \"save\"\n", &row("rowId"), ""), Some(6)),
        ("unknown state", base("  state rowId = \"other\"\n  action change(next: string)\n    rowId = next\n", &row("rowId"), ""), Some(8)),
        ("disjoint enum", base("  state rowId: enum<\"one\", \"two\"> = \"one\"\n  action change(next: enum<\"one\", \"two\">)\n    rowId = next\n", &row("rowId"), ""), None),
        ("enum collision", base("  state rowId: enum<\"one\", \"save\"> = \"one\"\n  action change(next: enum<\"one\", \"save\">)\n    rowId = next\n", &row("rowId"), ""), Some(8)),
        ("literal prop", base("", "      Item(rowId=\"one\")\n      Item(rowId=\"two\")\n", child), None),
        ("prop collision", base("", "      Item(rowId=\"one\")\n      Item(rowId=\"save\")\n", child), Some(6)),
    ];
    let mut failures = Vec::new();
    for (name, source, collision) in cases {
        let entry = app.write(&source);
        if let Err(error) = contract::compile_path(&entry) {
            failures.push(format!("{name} fixture did not compile: {error}"));
            continue;
        }
        let result = check(&app.0, "save", "opacity", "0.5");
        let passed = match (collision, &result) {
            (None, Ok(edit)) => {
                assert_eq!(
                    apply(&source, "save", "opacity", "0.5").unwrap().0,
                    edit.after
                );
                edit.after.contains("testId=\"save\" opacity=0.5")
            }
            (Some(line), Err(Refusal::Target(message))) => {
                message.contains(&format!("app.contract:{line}:"))
            }
            _ => false,
        };
        if !passed {
            failures.push(format!("{name}: {result:?}"));
        }
        assert_eq!(fs::read_to_string(entry).unwrap(), source);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn seeded_edits_cannot_change_comments_or_whitespace_outside_the_attribute() {
    let before = "component App\n  view\n    text \"A\" testId=\"x\" opacity=1\n    // Keep this comment.\n    \n";
    let expected = "component App\n  view\n    text \"A\" testId=\"x\" opacity=0.5\n    // Keep this comment.\n    \n";
    let mut file = parse(before).unwrap();
    let head = file.components[0].view[0].span();
    let value = before.find("opacity=1").unwrap() + "opacity=".len();
    let cut = value..value + 1;
    assert!(proves_edit(
        before,
        expected,
        &cut,
        &mut file,
        head,
        "opacity",
        Some("0.5")
    ));
    let changes = [
        ("comment", "Keep this comment.", "Changed comment."),
        ("indentation", "    \n", " \n"),
    ];
    let mut accepted = vec![];
    for (label, from, to) in changes {
        assert_eq!(expected.matches(from).count(), 1, "{label}");
        let seed = expected.replacen(from, to, 1);
        let mut file = parse(before).unwrap();
        assert!(same_except_property(
            &mut file.clone(),
            &seed,
            head,
            "opacity",
            Some("0.5")
        ));
        if proves_edit(before, &seed, &cut, &mut file, head, "opacity", Some("0.5")) {
            accepted.push(label);
        }
    }
    assert!(
        accepted.is_empty(),
        "the write proof accepted changed {accepted:?}"
    );
}

#[test]
fn a_live_stage_names_its_owner_and_is_reclaimed_when_the_process_exits() {
    use exact_session_host::lease::{process_identity, Holder, Registry};
    use std::process::{Command, Stdio};

    let temp = std::env::temp_dir().join(format!("exact-stage-owner-{}", std::process::id()));
    fs::create_dir(&temp).unwrap();
    let path = temp.join("app.contract");
    fs::write(&path, "before").unwrap();
    let resource = format!("edit:{}", path.canonicalize().unwrap().display());
    let mut owner = Command::new("sh")
        .args(["-c", "read input"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = owner.id();
    let lease = Registry::machine()
        .unwrap()
        .claim(
            &resource,
            Holder {
                session: "first-writer".into(),
                app: temp.display().to_string(),
                pid,
                process: process_identity(pid).unwrap().unwrap(),
            },
            None,
        )
        .unwrap();
    let temporary = path.with_added_extension("edit");
    fs::write(&temporary, "first candidate").unwrap();
    let blocked = stage_text(&path, "before", "second candidate")
        .err()
        .unwrap();
    assert!(
        blocked.contains("held by session first-writer"),
        "{blocked}"
    );
    assert_eq!(fs::read_to_string(&temporary).unwrap(), "first candidate");
    drop(owner.stdin.take());
    owner.wait().unwrap();

    stage_text(&path, "before", "second candidate")
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "second candidate");
    assert!(!temporary.exists());
    drop(lease);
    fs::remove_dir_all(temp).unwrap();
}

#[test]
fn compiled_prop_edits_only_rewrite_the_addressed_use() {
    let app = tempfile::tempdir().unwrap();
    let path = app.path().join("app.contract");
    for body in [
        "    text label testId=label opacity=alpha",
        "    text label testId=alias opacity=fade",
        "    column\n      for item in [label] key=item\n        for value in [alpha] key=value\n          text item testId=item opacity=value",
        "    column\n      match some(label)\n        case some(item)\n          text item testId=item opacity=fade\n        case none\n          text label",
    ] {
        let src = format!(
            "component App\n  view\n    column\n      Badge(label=\"a\", alpha=0.25)\n      Badge(label=\"b\", alpha=0.5)\ncomponent Badge\n  props\n    label: string\n    alpha: number\n  derive alias = label\n  derive fade = alpha\n  view\n{body}\n"
        );
        std::fs::write(&path, &src).unwrap();
        for (property, value, arg) in [
            ("opacity", "0.75", "label=\"b\", alpha=0.75"),
            ("testId", "c", "label=\"c\", alpha=0.5"),
        ] {
            let edited = super::check(app.path(), "b", property, value).unwrap();
            let expected = src.replace("label=\"b\", alpha=0.5", arg);
            let accepts = |after: &str| after == expected;
            assert!(accepts(&edited.after), "{body}: {}", edited.after);
            let wrong_use = super::check(app.path(), "a", property, value).unwrap();
            assert!(!accepts(&wrong_use.after), "the first-use seed escaped");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), src);
        }
    }
}

#[test]
fn removing_a_computed_style_names_that_it_reads_no_single_argument() {
    let app = tempfile::tempdir().unwrap();
    let src = "component App\n  view\n    column\n      Badge(label=\"a\", alpha=0.25)\n      Badge(label=\"b\", alpha=0.5)\ncomponent Badge\n  props\n    label: string\n    alpha: number\n  view\n    text label testId=label opacity=(alpha / 2) margin-top=alpha\n";
    std::fs::write(app.path().join("app.contract"), src).unwrap();
    let remove = |property| {
        let change = exact_session_host::StyleChange::Remove;
        super::check_target(app.path(), "b".into(), property, change, None).unwrap_err()
    };
    let computed = remove("opacity");
    assert!(
        computed
            .message()
            .contains("does not read one component argument"),
        "{}",
        computed.message()
    );
    let argument = remove("margin-top");
    assert!(
        argument
            .message()
            .contains("is supplied by a component argument"),
        "{}",
        argument.message()
    );
    assert_eq!(
        std::fs::read_to_string(app.path().join("app.contract")).unwrap(),
        src
    );
}

#[test]
fn computed_component_arguments_refuse_at_their_use() {
    let app = tempfile::tempdir().unwrap();
    let path = app.path().join("app.contract");
    let src = "component App\n  derive half = 0.5\n  view\n    column\n      Badge(label=\"a\", alpha=0.25)\n      Badge(label=\"b\", alpha=half)\ncomponent Badge\n  props\n    label: string\n    alpha: number\n  view\n    text label testId=label opacity=alpha\n";
    std::fs::write(&path, src).unwrap();
    let refused = super::check(app.path(), "b", "opacity", "0.75").unwrap_err();
    let diagnostic = refused.diagnostic();
    assert_eq!(diagnostic.id, "session.no-target");
    let at = diagnostic.range.expect("the refusal names the use's span");
    let start = src.find("Badge(label=\"b\", alpha=half)").unwrap();
    assert_eq!(
        at,
        exact_diag::Range::in_text(
            "app.contract",
            src,
            start,
            start + "Badge(label=\"b\", alpha=half)".len()
        )
    );
    assert!(refused.message().contains("`alpha`"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), src);
}

#[test]
fn an_outer_prop_refuses_at_the_inner_use_even_when_its_plan_argument_is_constant() {
    let app = tempfile::tempdir().unwrap();
    let path = app.path().join("app.contract");
    let src = r#"component App
  view
    column
      Panel(amount=0.5)
component Panel
  props
    amount: number
  view
    row
      Badge(label="a", alpha=0.25)
      Badge(label="b", alpha=amount)
component Badge
  props
    label: string
    alpha: number
  view
    text label testId=label opacity=alpha
"#;
    std::fs::write(&path, src).unwrap();
    let plan = contract::compile_path(&path).unwrap();
    assert_eq!(plan.component_defs.len(), 1);
    let refused = super::check(app.path(), "b", "opacity", "0.75").unwrap_err();
    let range = refused.diagnostic().range.unwrap();
    assert_eq!(
        &src[range.start..range.end],
        "Badge(label=\"b\", alpha=amount)"
    );
    assert!(refused.message().contains("`alpha`"));
    let duplicate = src.replace("label=\"a\"", "label=\"b\"");
    std::fs::write(&path, &duplicate).unwrap();
    let refused = super::check(app.path(), "b", "opacity", "0.75").unwrap_err();
    assert!(refused.message().contains("ambiguous"), "{refused:?}");
    assert_eq!(std::fs::read_to_string(path).unwrap(), duplicate);
}

#[test]
fn derived_component_ids_do_not_shadow_an_unrelated_literal() {
    let app = tempfile::tempdir().unwrap();
    let source = r#"component App
  view
    column
      text "save" testId="save" opacity=0.5
      Badge(label="a", alpha=0.25)
      Badge(label="b", alpha=0.5)
component Badge
  props
    label: string
    alpha: number
  derive tag = `badge-${label}`
  view
    text label testId=tag opacity=alpha
"#;
    std::fs::write(app.path().join("app.contract"), source).unwrap();
    let edit = super::check(app.path(), "save", "opacity", "0.75").unwrap();
    assert_eq!(edit.after, source.replace("opacity=0.5", "opacity=0.75"));
    let edit = super::check(app.path(), "badge-b", "opacity", "0.75").unwrap();
    assert_eq!(edit.after, source.replace("alpha=0.5", "alpha=0.75"));
}

#[test]
fn signed_component_argument_is_replaced_and_proved_whole() {
    let app = tempfile::tempdir().unwrap();
    let path = app.path().join("app.contract");
    for (old, new) in [("-8", "2"), ("2", "-8"), ("(-8)", "-2")] {
        let source = format!("component App\n  view\n    column\n      Badge(id=\"a\", offset=1)\n      Badge(id=\"b\", offset={old})\ncomponent Badge\n  props\n    id: string\n    offset: number\n  view\n    text id testId=id margin-top=offset\n");
        std::fs::write(&path, &source).unwrap();
        let edit = super::check(app.path(), "b", "margin-top", new).unwrap();
        assert_eq!(
            edit.after,
            source.replace(&format!("offset={old}"), &format!("offset={new}"))
        );
        assert_eq!(edit.place().was, old);
    }
}

#[test]
fn a_computed_component_id_names_its_argument_and_the_whole_call() {
    let app = tempfile::tempdir().unwrap();
    let path = app.path().join("app.contract");
    let source = r#"component App
  state currentId = "b"
  action rename
    currentId = "c"
  view
    column
      button "rename" press=rename
      Badge(label="a")
      Badge(label=currentId)
component Badge
  props
    label: string
  view
    text label testId=label opacity=0.5
"#;
    std::fs::write(&path, source).unwrap();
    let refusal = super::check(app.path(), "b", "opacity", "0.75").unwrap_err();
    assert!(refusal.message().contains("`label`"), "{refusal:?}");
    let range = refusal.diagnostic().range.unwrap();
    assert_eq!(&source[range.start..range.end], "Badge(label=currentId)");
    assert_eq!(std::fs::read_to_string(path).unwrap(), source);
}

#[test]
fn argument_replacement_in_an_imported_caller_proves_the_matched_span() {
    let app = tempfile::tempdir().unwrap();
    std::fs::write(
        app.path().join("app.contract"),
        "use Panel from \"./panel.contract\"\ncomponent App\n  view\n    column\n      Panel()\n",
    )
    .unwrap();
    let panel = r#"component Panel
  view
    column
      Badge(id="a", alpha=0.25)
      Badge(id="b", alpha=0.5)
component Badge
  props
    id: string
    alpha: number
  view
    text id testId=id opacity=alpha
"#;
    std::fs::write(app.path().join("panel.contract"), panel).unwrap();
    let edit = super::locate_in(app.path(), "b", "opacity", "0.75", &[]).unwrap();
    assert_eq!(
        edit.path,
        app.path().join("panel.contract").canonicalize().unwrap()
    );
    assert_eq!(edit.after, panel.replace("alpha=0.5", "alpha=0.75"));
}

#[test]
fn dynamic_ids_with_a_disjoint_prefix_allow_the_literal_target() {
    let app = tempfile::tempdir().unwrap();
    let source = r#"component App
  state label = "save"
  state other = "other"
  view
    column
      Badge(label=label)
      Badge(label="second")
      text "Save" testId="save" opacity=0.5
      text "Other" testId=other
component Badge
  props
    label: string
  view
    text label testId=`badge-${label}`
"#;
    std::fs::write(app.path().join("app.contract"), source).unwrap();
    let edit = super::locate_in(app.path(), "save", "opacity", "0.75", &[]).unwrap();
    assert_eq!(edit.after, source.replace("opacity=0.5", "opacity=0.75"));
    assert!(super::locate_in(app.path(), "badge-save", "opacity", "0.75", &[]).is_err());
}

#[test]
fn ordinary_elements_replace_the_full_parenthesized_literal() {
    let app = tempfile::tempdir().unwrap();
    let source = "component App\n  view\n    text \"Save\" testId=\"save\" opacity=(0.5)\n";
    std::fs::write(app.path().join("app.contract"), source).unwrap();
    let target = |expect| super::StyleTarget {
        expect: Some(expect),
        .."save".into()
    };
    assert!(matches!(
        super::check_target(app.path(), target("0.5"), "opacity", "0.75", None),
        Err(super::Refusal::Expectation(..))
    ));
    let edit = super::check_target(app.path(), target("(0.5)"), "opacity", "0.75", None).unwrap();
    assert_eq!(edit.place().was, "(0.5)");
    assert_eq!(edit.after, source.replace("(0.5)", "0.75"));
}

#[cfg(unix)]
#[test]
fn a_linked_package_edit_refusal_names_the_public_call_site() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let package = temp.path().join("package");
    std::fs::create_dir_all(app.join("node_modules")).unwrap();
    std::fs::create_dir(&package).unwrap();
    std::fs::write(
        package.join("package.json"),
        r#"{"name":"badges","version":"1.0.0"}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(&package, app.join("node_modules/badges")).unwrap();
    let entry = r#"use Panel from "badges"
component App
  state label = "b"
  view
    column
      Panel(id=label)
      Panel(id="a")
"#;
    let linked = r#"component Panel
  props
    id: string
  view
    column
      Badge(id=id)
component Badge
  props
    id: string
  view
    text id testId=id margin-top=4
"#;
    std::fs::write(app.join("app.contract"), entry).unwrap();
    let file = package.join("index.contract");
    std::fs::write(&file, linked).unwrap();
    let refused = super::check(&app, "b", "margin-top", "8").unwrap_err();
    let diagnostic = refused.diagnostic();
    let call = "Badge(id=id)";
    let start = linked.find(call).unwrap();
    assert_eq!(
        diagnostic.range,
        Some(exact_diag::Range::in_text(
            "badges/index.contract",
            linked,
            start,
            start + call.len()
        ))
    );
    assert!(diagnostic
        .message
        .contains("computed component argument `id`"));
    assert!(!diagnostic.message.contains(temp.path().to_str().unwrap()));
    assert_eq!(std::fs::read_to_string(file).unwrap(), linked);
    assert_eq!(
        std::fs::read_to_string(app.join("app.contract")).unwrap(),
        entry
    );
}

#[test]
fn a_shared_literal_edit_uses_the_imported_declarations_local_span() {
    use crate::Resolved;
    use exact_engine_api::{Answered, Engine, Question};

    let app = tempfile::tempdir().unwrap();
    let entry = r#"use Badge from "./badge.contract"
component App
  view
    column
      Badge(id="a")
      Badge(id="b")
"#;
    let badge =
        "component Badge\n  props\n    id: string\n  view\n    text id testId=id margin-top=4\n";
    std::fs::write(app.path().join("app.contract"), entry).unwrap();
    let path = app.path().join("badge.contract");
    std::fs::write(&path, badge).unwrap();
    let edit = locate_in(app.path(), "b", "margin-top", "8", &[]).unwrap();
    mapped(&edit).unwrap();
    assert_eq!(edit.path, path.canonicalize().unwrap());
    assert_eq!(edit.after, badge.replace("margin-top=4", "margin-top=8"));
    let staged = stage(&edit).unwrap();
    drop(staged);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), badge);
    commit(&edit).unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), edit.after);
    let mut engine = crate::core_engine(app.path()).unwrap();
    engine.open("/").unwrap();
    for id in ["a", "b"] {
        let Answered::Node(Some(node)) =
            engine.sync(Question::Find { test_id: id.into() }).unwrap()
        else {
            panic!("badge {id} is not mounted");
        };
        assert_eq!(
            engine.style_trace(node, "margin_top").unwrap()[0].value,
            "8px"
        );
    }
    assert_eq!(
        std::fs::read_to_string(app.path().join("app.contract")).unwrap(),
        entry
    );
}
