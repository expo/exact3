use std::path::Path;

const SOURCE: &str = include_str!("../corpus/origin-collection.contract");

#[test]
fn origin_collection_formatter_keeps_the_corpus_fixture() {
    assert_eq!(contract_syntax::fmt::format(SOURCE).unwrap(), SOURCE);
}

pub(crate) fn assert_port_refusal(error: &contract::CompileError) {
    assert_eq!(error.pass, "lower", "{error}");
    assert_eq!(error.id, "lower-collection-port", "{error}");
    assert_eq!(
        (error.span.line, error.span.col, error.span.end_col),
        (4, 1, 11)
    );
    assert_eq!(
        error.message,
        "no target carries the collection port yet for `notes`"
    );
}

fn notes_path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../corpus/origin-collection.contract")
}

const WRITE_ELEMENT: &str = include_str!("fixtures/write-element.contract");
const WRITE_COMPONENT: &str = include_str!("fixtures/write-component.contract");

#[test]
fn contextual_write_views_keep_their_old_compilation() {
    assert!(
        contract::compile(WRITE_ELEMENT).is_ok(),
        "{:?}",
        contract::compile(WRITE_ELEMENT).err()
    );
    for src in [
        include_str!("fixtures/write-method-attribute.contract"),
        include_str!("fixtures/write-method-positional.contract"),
    ] {
        assert!(
            contract::compile(src).is_ok(),
            "{:?}",
            contract::compile(src).err()
        );
    }
    let component = contract_syntax::parse(WRITE_COMPONENT).unwrap();
    assert!(contract_types::check(&component, contract_lower::tags::style).is_ok());
    let error = contract::compile(WRITE_COMPONENT).unwrap_err();
    assert_eq!(error.id, "lower-unknown-tag", "{error}");
    for src in [WRITE_ELEMENT, WRITE_COMPONENT] {
        assert!(contract_syntax::fmt::format(src).is_ok());
    }
}

#[test]
fn origin_entry_points_refuse_at_declaration() {
    use contract::{Manifest, SourceMap, Stop};
    use contract_lower::{CaptureSites, Profile};
    fn one<T>(result: Result<T, contract::CompileError>) -> Vec<contract::CompileError> {
        result.err().into_iter().collect()
    }
    fn many<T>(result: Result<T, Vec<contract::CompileError>>) -> Vec<contract::CompileError> {
        result.err().unwrap_or_default()
    }
    let path = notes_path();
    let path = path.as_path();
    let folder = path.parent().unwrap();
    let file = contract_syntax::parse(SOURCE).unwrap();
    let mut manifest = Manifest::read(folder).unwrap();
    manifest.json["watch"] = serde_json::json!({
        "source": "origin-collection.contract", "component": "Notes"
    });
    let watch = manifest.watch().unwrap().unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let activity = contract::Activity {
        kind: "NoteActivity".into(),
        title: None,
        description: None,
        component: "Notes".into(),
        state: "Note".into(),
        preview: serde_json::json!({}),
        push: false,
        frequent: false,
    };
    let widget = contract::Widget {
        kind: "NoteWidget".into(),
        title: None,
        description: None,
        families: vec![],
        watch_families: vec![],
        component: "Notes".into(),
        props: "Note".into(),
        refresh: "refreshNotes".into(),
        requires_secrets: false,
        preview: serde_json::json!({}),
        configuration: None,
    };
    let entries = Sources::new("collection-entries");
    entries.write("app.contract", SOURCE);
    entries.write("origin-collection.contract", SOURCE);
    let advised = contract::compile_path_advised(path, false, Profile::Terminal);
    assert!(advised.compiled.1.is_empty(), "{:?}", advised.compiled.1);
    assert!(advised.clocks.is_empty(), "{:?}", advised.clocks);
    let mut cases = Vec::from([
        ("compile", one(contract::compile(SOURCE))),
        ("compile_warned", one(contract::compile_warned(SOURCE).0)),
        ("compile_terminal", one(contract::compile_terminal(SOURCE))),
        ("compile_path", one(contract::compile_path(path))),
        (
            "compile_path_mapped",
            one(contract::compile_path_mapped(path)),
        ),
        (
            "compile_path_source",
            one(contract::compile_path_source(path, SOURCE)),
        ),
        (
            "compile_path_source_mapped",
            one(contract::compile_path_source_mapped(path, SOURCE)),
        ),
        (
            "compile_path_all",
            many(contract::compile_path_all(path, false)),
        ),
        (
            "compile_path_all mapped",
            many(contract::compile_path_all(path, true)),
        ),
        (
            "compile_path_source_all",
            many(contract::compile_path_source_all(path, SOURCE, true)),
        ),
        (
            "compile_path_all_unchecked",
            many(contract::compile_path_all_unchecked(path, false)),
        ),
        (
            "compile_path_all_warned",
            many(contract::compile_path_all_warned(path, false).0),
        ),
        (
            "compile_path_all_with_warnings",
            many(contract::compile_path_all_with_warnings(path, true).0),
        ),
        (
            "compile_path_mapped_with_omissions release",
            many(contract::compile_path_mapped_with_omissions(path, false)),
        ),
        (
            "compile_path_mapped_with_omissions development",
            many(contract::compile_path_mapped_with_omissions(path, true)),
        ),
        (
            "SourceMap::compile_path_capturing",
            one(SourceMap::compile_path_capturing(path, CaptureSites::None)),
        ),
        (
            "SourceMap::compile_path_source_capturing",
            one(SourceMap::compile_path_source_capturing(
                path,
                SOURCE,
                CaptureSites::None,
            )),
        ),
        ("compile_path_advised", many(advised.compiled.0)),
        (
            "check_path_reusing",
            contract::check_path_reusing(path, &mut None, Stop::View)
                .first
                .into_iter()
                .collect(),
        ),
        (
            "compile_path_terminal",
            many(contract::compile_path_terminal(path)),
        ),
        (
            "compile_watch",
            many(contract::compile_watch(folder, &watch)),
        ),
        ("watch::check", many(contract::watch::check(&file))),
        (
            "symbols_json",
            contract::symbols_json(path, None)
                .err()
                .map_or_else(Vec::new, |p| p.errors),
        ),
        (
            "editor_symbols_json",
            contract::editor_symbols_json(path, None)
                .err()
                .map_or_else(Vec::new, |p| p.errors),
        ),
        (
            "testing::compile_snapshot",
            one(contract::testing::compile_snapshot(SOURCE).0),
        ),
        (
            "testing::compile_snapshot_at",
            one(contract::testing::compile_snapshot_at(SOURCE, path).0),
        ),
        (
            "compile_path_for_rust",
            many(contract::compile_path_for_rust(path)),
        ),
        ("lean::lean", one(contract::lean::lean(SOURCE, "notes"))),
        (
            "lean::lean_plain",
            one(contract::lean::lean_plain(SOURCE, "notes")),
        ),
        (
            "lean::lean_path",
            one(contract::lean::lean_path(path, "notes")),
        ),
        (
            "lean::lean_path_plain",
            one(contract::lean::lean_path_plain(path, "notes")),
        ),
        (
            "lean::lean_components",
            one(contract::lean::lean_components(SOURCE, "notes")),
        ),
        (
            "lean::lean_components_path",
            one(contract::lean::lean_components_path(path, "notes")),
        ),
        (
            "lean::emit_checked",
            one(contract::lean::emit_checked(&checked, "notes")),
        ),
        (
            "snapshot::compile",
            many(contract::snapshot::compile(SOURCE, &widget)),
        ),
        (
            "snapshot::compile_activity",
            many(contract::snapshot::compile_activity(SOURCE, &activity)),
        ),
        (
            "snapshot::compile_entries",
            many(contract::snapshot::compile_entries(&entries.0, &manifest)),
        ),
        (
            "check_properties_path",
            many(contract::check_properties_path(path, &[])),
        ),
        (
            "check_suggestions_path",
            many(contract::check_suggestions_path(path, &[])),
        ),
        ("load_program", many(contract::load_program(path))),
        ("shortcut_findings", many(contract::shortcut_findings(path))),
        ("surface_findings", many(contract::surface_findings(path))),
        (
            "resource_clock_warnings",
            many(contract::resource_clock_warnings(path)),
        ),
        ("fix_uses", many(contract::fix_uses(path))),
        (
            "formatter admission",
            one(contract_syntax::fmt::format_checked(SOURCE, |file| {
                contract_lower::check_collection_port(file).map_err(contract::CompileError::from)
            })),
        ),
    ]);
    cases.push((
        "check_path_reusing whole",
        contract::check_path_reusing(path, &mut None, Stop::Refusal)
            .first
            .into_iter()
            .collect(),
    ));
    let failures: Vec<_> = cases
        .iter()
        .filter(|(_, errors)| {
            errors.len() != 1
                || errors[0].id != "lower-collection-port"
                || (
                    errors[0].span.line,
                    errors[0].span.col,
                    errors[0].span.end_col,
                ) != (4, 1, 11)
        })
        .collect();
    assert!(failures.is_empty(), "{failures:#?}");
    for (_, errors) in cases {
        assert_port_refusal(&errors[0]);
    }

    let cli_source = entries.0.join("app.contract");
    let script_source = concat!(
        "shape Note\n",
        "  id: string\n",
        "  title: string\n",
        "collection notes: Note key id origin\n",
        "  order (id)\n",
        "test \"sample\"\n",
        "  reload\n",
    );
    let script_path = entries.write("sample.test.contract", script_source);
    for arguments in [
        &["symbols"][..],
        &["symbols", "--editor"],
        &["fmt"],
        &["fmt", "--check"],
        &["fmt", "--stdout"],
        &["fmt", "--uses"],
        &["test"],
    ] {
        let input = if arguments[0] == "test" {
            &script_path
        } else {
            &cli_source
        };
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_contract"))
            .args(arguments)
            .arg(input)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{arguments:?}: {output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(stderr.lines().count(), 1, "{arguments:?}: {stderr}");
        assert!(stderr.contains(":4:1 [lower-collection-port] no target carries the collection port yet for `notes`"), "{arguments:?}: {stderr}");
        if arguments[0] == "symbols" {
            let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            let errors = response["errors"].as_array().unwrap();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0]["end_col"], 11);
        } else {
            assert!(output.stdout.is_empty(), "{arguments:?}");
            assert_eq!(std::fs::read_to_string(&cli_source).unwrap(), SOURCE);
        }
    }
}

#[test]
fn conditional_put_field_lowers_and_opens() {
    use exact_plan::collection::Operation;

    let source = SOURCE.replace(
        "write notes.put(Note(id=n.id, title=draft))",
        "write notes.put(Note(id=n.id, title=(draft == \"\" ? \"a\" : \"b\")))",
    );
    assert_ne!(source, SOURCE);
    let file = contract_syntax::parse(&source).unwrap();
    let selected = open_selected_with_and_without_provenance(&file);
    let site = selected
        .declaration()
        .sites
        .iter()
        .find(|site| site.operation == Operation::Put)
        .unwrap();
    assert!(selected
        .plan()
        .code(site.argument)
        .contains(&(exact_plan::Opcode::JumpIfFalse as u8)));
}

#[test]
fn lifted_write_result_keeps_its_child_scope_and_slots() {
    use exact_plan::collection::Operation;
    use exact_plan::{Opcode, TypeKind};

    let source = r#"shape Note
  id: string
collection notes: Note key id origin
  order (id)
component App
  state saved = false
  view
    Child()
component Child
  action edit
    write saved = notes.remove("a")
  view
    text "ok"
"#;
    let file = contract_syntax::parse(source).unwrap();
    contract_types::check(&file, contract_lower::tags::style).unwrap();
    let same_component = source.replace(
        "component Child\n",
        "component Child\n  state saved = false\n",
    );
    let file = contract_syntax::parse(&same_component).unwrap();
    let refusal = contract_types::check(&file, contract_lower::tags::style)
        .err()
        .unwrap();
    assert_eq!(
        (refusal.id, refusal.span.line, refusal.span.col),
        ("type-write-result-name", 12, 11)
    );

    // The port requires a window. Keep the same names and action placement.
    let source = source.replace(
        "    Child()\n",
        "    column\n      Child()\n      list virtualized=true height=384 estimated-item-height=48\n        for n in notes\n          text n.id\n",
    ).replace("    text \"ok\"\n", "    button \"Edit\" press=edit\n");
    let file = contract_syntax::parse(&source).unwrap();
    let opened = open_selected_with_and_without_provenance(&file);
    let plan = opened.plan();
    let [site] = opened.declaration().sites.as_slice() else {
        panic!("expected one lifted write placement");
    };
    assert_eq!(site.operation, Operation::Remove);
    let action = plan.action(site.action);
    assert!(plan.str(action.name).starts_with("edit#"), "{action:?}");
    assert_eq!(
        &plan.code(action.body)[site.statement_offset as usize..][..2],
        [Opcode::None as u8, Opcode::Pop as u8],
    );
    let result = plan.slot(site.result.unwrap());
    let pending = plan.slot(site.pending.unwrap());
    let parent = plan
        .slots
        .iter()
        .find(|slot| plan.str(slot.name) == "saved")
        .unwrap();
    assert_eq!(plan.type_(parent.ty).kind, TypeKind::Bool);
    assert_eq!(
        plan.code(parent.init),
        [Opcode::Bool as u8, 0, Opcode::Return as u8]
    );
    assert_eq!(plan.type_(result.ty).kind, TypeKind::Option);
    assert_eq!(plan.type_(pending.ty).kind, TypeKind::Bool);
    assert_ne!(plan.str(result.name), "saved");
    assert_ne!(plan.str(pending.name), "saved");
}

fn open_selected_with_and_without_provenance(
    file: &contract_syntax::File,
) -> exact_plan::collection::CollectionPlan {
    use contract_lower::LoweredPlan::Collection;
    use exact_plan::collection::{Admission, CollectionPlan};

    let checked = contract_types::check_all(file, true, contract_lower::tags::style, None).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    let Collection(release, bytes) =
        contract_lower::lower_with_collection_port(&checked, &analysis, None).unwrap()
    else {
        panic!("expected the release collection envelope");
    };
    let (Collection(development, mapped_bytes), _) =
        contract_lower::lower_with_collection_port_mapped(&checked, &analysis, None).unwrap()
    else {
        panic!("expected the development collection envelope");
    };
    assert_eq!(bytes, mapped_bytes);
    let opened = CollectionPlan::decode(&bytes, Admission::Open).unwrap();
    assert_eq!(opened, release);
    assert_eq!(opened, development);
    opened
}

/// A file of declarations alone takes the declaration check, not the full one: a row
/// field its origin cannot hold is refused there too, beside the port's refusal.
#[test]
fn symbols_of_a_declaration_only_file_refuse_an_unheld_field_and_the_port() {
    let sources = Sources::new("declared-only-field");
    let path = sources.write(
        "rows.contract",
        "shape Note\n  id: string\n  tags: string[]\ncollection notes: Note key id origin\n  order (id)\n",
    );
    for (entry, symbols) in [
        (
            "symbols_json",
            contract::symbols_json as fn(&Path, Option<&str>) -> _,
        ),
        ("editor_symbols_json", contract::editor_symbols_json),
    ] {
        let errors = symbols(&path, None)
            .err()
            .map_or_else(Vec::new, |p| p.errors);
        let ids: Vec<&str> = errors.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            ["type-collection-field", "lower-collection-port"],
            "{entry}"
        );
    }
}

struct Sources(std::path::PathBuf);

impl Sources {
    fn new(case: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("origin-collections-{case}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // The compiler reports canonical paths, and macOS's temporary directory is a symlink.
        Self(dir.canonicalize().unwrap())
    }

    fn write(&self, file: &str, source: &str) -> std::path::PathBuf {
        let path = self.0.join(file);
        std::fs::write(&path, source).unwrap();
        path
    }
}

impl Drop for Sources {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn assert_file_refusal(
    path: &Path,
    located_in: &Path,
    id: &str,
    at: (u32, u32, u32),
    remedy: &str,
) {
    let errors = contract::compile_path_all(path, false)
        .err()
        .expect("expected refusal");
    assert_eq!(errors.len(), 1, "{errors:?}");
    let error = &errors[0];
    assert_eq!(error.id, id, "{error}");
    assert_eq!(error.file.as_deref(), Some(located_in), "{error}");
    assert_eq!(
        (error.span.line, error.span.col, error.span.end_col),
        at,
        "{error}"
    );
    assert!(error.message.contains(remedy), "{error}");
}

#[test]
fn origin_collection_import_requires_a_declaration_in_the_using_file() {
    let files = Sources::new("collection-import");
    files.write("rows.contract", SOURCE);
    let app = files.write(
        "app.contract",
        "use notes from \"./rows.contract\"\ncomponent App\n  view\n    text \"ok\"\n",
    );
    assert_file_refusal(
        &app,
        &app,
        "contract-use-collection",
        (1, 5, 10),
        "declare the collection in the file that uses it",
    );
}

#[test]
fn origin_write_in_a_second_file_requires_a_local_collection() {
    let files = Sources::new("collection-write");
    let child = files.write(
        "rows.contract",
        "component Rows\n  action change\n    write notes.remove(\"a\")\n  view\n    text \"ok\"\n",
    );
    let app = files.write(
        "app.contract",
        &format!(
            "use Rows from \"./rows.contract\"\n{}component App\n  view\n    Rows()\n",
            SOURCE.split_once("component Notes").unwrap().0
        ),
    );
    assert_file_refusal(
        &app,
        &child,
        "type-write-target",
        (3, 11, 16),
        "declare the collection in the file that uses it",
    );
}

#[test]
fn origin_write_status_is_local_to_the_file_of_its_action() {
    let files = Sources::new("collection-status");
    let members = files.write(
        "more.contract",
        "members Notes\n  derive busy = pending(saved)\n",
    );
    let app = files.write(
        "app.contract",
        &SOURCE
            .replace(
                "component Notes\n",
                "component Notes\n  members \"./more.contract\"\n",
            )
            .replace("write notes.put", "write saved = notes.put"),
    );
    assert_file_refusal(
        &app,
        &members,
        "type-pending-argument",
        (2, 25, 30),
        "read the write status in the file of the action that writes",
    );
}

#[test]
fn origin_second_collection_is_refused_through_use_or_members() {
    for (case, access, body) in [
        (
            "use",
            "use Rows from \"./rows.contract\"\n",
            "component Rows\n  view\n    text \"ok\"\n",
        ),
        ("members", "", "members App\n  state label = \"ok\"\n"),
    ] {
        let files = Sources::new(case);
        let rows = files.write(
            "rows.contract",
            &format!("shape Other\n  id: string\ncollection archive: Other key id origin\n  order (id)\n{body}"),
        );
        let (member, view) = if case == "use" {
            ("", "Rows()")
        } else {
            ("  members \"./rows.contract\"\n", "text label")
        };
        let decl = SOURCE.split_once("component Notes").unwrap().0;
        let app = files.write(
            "app.contract",
            &format!("{access}{decl}component App\n{member}  view\n    {view}\n"),
        );
        assert_file_refusal(&app, &rows, "type-collection-count", (3, 1, 11), "`notes`");
    }
}

#[test]
fn origin_formatter_checks_the_collection_reached_by_a_proposed_import() {
    let files = Sources::new("collection-formatter-import");
    let rows = files.write("rows.contract", SOURCE);
    let source = "component App\n  view\n    Notes()\n";
    for (arguments, status) in [(&["fmt"][..], 0), (&["fmt", "--uses"], 1)] {
        let app = files.write("app.contract", source);
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_contract"))
            .args(arguments)
            .arg(&app)
            .output()
            .unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            (
                output.status.code(),
                std::fs::read_to_string(&app).unwrap().as_str()
            ),
            (Some(status), source),
            "{arguments:?}: {stderr}"
        );
        assert_eq!(std::fs::read_to_string(&rows).unwrap(), SOURCE);
        if status == 1 {
            assert!(output.stdout.is_empty());
            assert!(
                stderr.contains("rows.contract:4:1 [lower-collection-port]"),
                "{stderr}"
            );
        }
    }
}

#[test]
fn origin_result_is_in_scope_above_its_action_in_a_members_file() {
    let files = Sources::new("collection-members-order");
    let app = files.write(
        "app.contract",
        "component App\n  members \"./rows.contract\"\n  view\n    text \"ok\"\n",
    );
    let decl = SOURCE.split_once("component Notes").unwrap().0;
    for body in [
        "  derive busy = pending(saved)\n  action edit\n    write saved = notes.remove(\"a\")\n",
        "  action edit\n    write saved = notes.remove(\"a\")\n  derive busy = pending(saved)\n",
    ] {
        let rows = files.write("rows.contract", &format!("{decl}members App\n{body}"));
        assert_file_refusal(&app, &rows, "lower-collection-port", (4, 1, 11), "`notes`");
    }
}

#[test]
fn selected_write_arguments_and_statuses_evaluate_in_the_ordinary_vm() {
    use exact_plan::{Code, Value};
    use exact_runner::vm::{self, Env};

    let source = SOURCE
        .replace("write notes.put(", "write saved = notes.put(")
        .replace(
            "  view\n",
            concat!(
                "  action saveWithLocal(n: Note)\n",
                "    let copy = n\n",
                "    save(copy)\n",
                "  derive saving = pending(saved)\n",
                "  derive saveFailed = failed(saved)\n",
                "  derive saveFailure = failure(saved)\n",
                "  view\n",
            ),
        );
    let file = contract_syntax::parse(&source).unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    let contract_lower::LoweredPlan::Collection(plan, bytes) =
        contract_lower::lower_with_collection_port(&checked, &analysis, None).unwrap()
    else {
        panic!("expected the selected envelope");
    };
    let opened = exact_plan::collection::CollectionPlan::decode(
        &bytes,
        exact_plan::collection::Admission::Open,
    )
    .unwrap();
    assert_eq!(opened, plan);
    let plan = opened.plan();
    let decl = opened.declaration();
    let strings = vm::intern(plan);
    let target = Value::record(vec![Value::str("target"), Value::str("old title")]);
    let params = [target];
    let env = Env {
        demand: None,
        plan,
        strings: &strings,
        router: None,
        lists: None,
        format: None,
        geometry: None,
        slots: &[],
        derives: &[],
        resources: (&[]).into(),
        params: &params,
        frames: &[],
        now_ms: 0.0,
        pending_resources: (&[]).into(),
        current_resources: (&[]).into(),
        failed_resources: (&[]).into(),
        failed_why: (&[]).into(),
        pending_mutations: &[],
        failed_mutations: &[],
        store_dependent_derives: &[],
        store_dependent_resources: (&[]).into(),
    };
    let mut slots: Vec<_> = plan
        .slots
        .iter()
        .map(|slot| vm::eval(plan.code(slot.init), &env, &[]).unwrap().value)
        .collect();
    let draft = plan
        .slots
        .iter()
        .position(|slot| plan.str(slot.name) == "draft")
        .unwrap();
    slots[draft] = Value::str("captured draft");
    let eval = |code: Code, slots: &[Value]| {
        vm::eval(plan.code(code), &Env { slots, ..env }, &[])
            .unwrap()
            .value
    };
    let site = |action: &str| {
        decl.sites
            .iter()
            .find(|site| plan.str(plan.action(site.action).name) == action)
            .unwrap()
    };
    let expected = Value::record(vec![Value::str("target"), Value::str("captured draft")]);
    assert_eq!(eval(site("save").argument, &slots), expected);
    assert_eq!(
        eval(site("add").argument, &slots),
        Value::record(vec![Value::str("captured draft")])
    );
    let remove_env = Env {
        slots: &slots,
        params: &[Value::str("target")],
        ..env
    };
    assert_eq!(
        vm::eval(plan.code(site("remove").argument), &remove_env, &[])
            .unwrap()
            .value,
        Value::str("target")
    );
    let inline = site("saveWithLocal");
    let action = plan.code(plan.action(inline.action).body);
    // This prefix binds the actual expanded locals. Borrow the argument's
    // instructions at the marker so the ordinary VM can evaluate both.
    let prefix = &action[..inline.statement_offset as usize];
    let mut capture = prefix.to_vec();
    capture.extend_from_slice(plan.code(inline.argument));
    assert_eq!(
        vm::eval(
            &capture,
            &Env {
                slots: &slots,
                ..env
            },
            &[]
        )
        .unwrap()
        .value,
        expected
    );
    assert!(vm::eval(
        action,
        &Env {
            slots: &slots,
            ..env
        },
        &[]
    )
    .is_ok());

    let result = inline.result.unwrap().0 as usize;
    let pending = inline.pending.unwrap().0 as usize;
    let status = |name: &str, slots: &[Value]| {
        let derive = plan
            .derives
            .iter()
            .find(|row| plan.str(row.name) == name)
            .unwrap();
        eval(derive.body, slots)
    };
    assert_eq!(status("saving", &slots), Value::Bool(false));
    assert_eq!(status("saveFailed", &slots), Value::Bool(false));
    assert_eq!(status("saveFailure", &slots), Value::Option(None));
    slots[pending] = Value::Bool(true);
    assert_eq!(status("saving", &slots), Value::Bool(true));
    assert_eq!(status("saveFailed", &slots), Value::Bool(false));
    let failure = Value::some(Value::record(vec![
        Value::str("full"),
        Value::str("Free space before saving again."),
        Value::str(""),
    ]));
    slots[result] = failure.clone();
    slots[pending] = Value::Bool(false);
    assert_eq!(status("saveFailed", &slots), Value::Bool(true));
    assert_eq!(status("saveFailure", &slots), failure);
    slots[pending] = Value::Bool(true);
    assert_eq!(status("saving", &slots), Value::Bool(true));
    assert_eq!(status("saveFailed", &slots), Value::Bool(true));
}

#[test]
fn canonical_notes_corpus_selects_its_collection_envelope() {
    use exact_plan::collection::{Admission, CollectionPlan, Operation};

    let file = contract_syntax::parse(SOURCE).unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    let lower =
        || match contract_lower::lower_with_collection_port(&checked, &analysis, None).unwrap() {
            contract_lower::LoweredPlan::Collection(plan, bytes) => (plan, bytes),
            other => panic!("Notes must select its collection envelope: {other:?}"),
        };
    let (selected, bytes) = lower();
    assert_eq!(bytes, lower().1);
    assert_eq!(
        CollectionPlan::decode(&bytes, Admission::Open).unwrap(),
        selected
    );
    let plan = selected.plan();
    let decl = selected.declaration();
    assert_eq!(decl.name, "notes");
    assert_eq!(decl.pitch, 48.0);
    assert_eq!(plan.str(plan.type_(decl.shape).name), "Note");
    assert_eq!(plan.str(plan.field(decl.key).name), "id");
    assert_eq!(plan.region(decl.region).kind, exact_plan::RegionKind::Each);
    assert_eq!(
        decl.sites
            .iter()
            .map(|site| (plan.str(plan.action(site.action).name), site.operation))
            .collect::<Vec<_>>(),
        [
            ("add", Operation::Add),
            ("save", Operation::Put),
            ("remove", Operation::Remove)
        ]
    );
    let body = plan.encode().len();
    println!(
        "Notes declarations={} bytes, ordinary body={body} bytes, envelope={} bytes",
        bytes.len() - body - 20,
        bytes.len()
    );
}

/// The selected plan of `source`, opened.
fn set_plan(source: &str) -> exact_plan::collection::CollectionPlan {
    use exact_plan::collection::{Admission, CollectionPlan};
    let file = contract_syntax::parse(source).unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    let contract_lower::LoweredPlan::Collection(_, bytes) =
        contract_lower::lower_with_collection_port(&checked, &analysis, None).unwrap()
    else {
        panic!("expected the selected envelope");
    };
    CollectionPlan::decode(&bytes, Admission::Open).unwrap()
}

/// Evaluate `code` with `slots` and `params` and nothing else.
fn eval_bare(
    plan: &exact_plan::Plan,
    code: exact_plan::Code,
    slots: &[exact_plan::Value],
    params: &[exact_plan::Value],
) -> Result<exact_plan::Value, exact_runner::Trap> {
    use exact_runner::vm::{self, Env};
    let strings = vm::intern(plan);
    let env = Env {
        demand: None,
        plan,
        strings: &strings,
        router: None,
        lists: None,
        format: None,
        geometry: None,
        slots,
        derives: &[],
        resources: (&[]).into(),
        params,
        frames: &[],
        now_ms: 0.0,
        pending_resources: (&[]).into(),
        current_resources: (&[]).into(),
        failed_resources: (&[]).into(),
        failed_why: (&[]).into(),
        pending_mutations: &[],
        failed_mutations: &[],
        store_dependent_derives: &[],
        store_dependent_resources: (&[]).into(),
    };
    vm::eval(plan.code(code), &env, &[]).map(|outcome| outcome.value)
}

fn set_site(
    opened: &exact_plan::collection::CollectionPlan,
) -> (usize, &exact_plan::collection::WriteSite) {
    let sites = &opened.declaration().sites;
    let set = exact_plan::collection::Operation::Set;
    sites
        .iter()
        .enumerate()
        .find(|(_, site)| site.operation == set)
        .unwrap()
}

#[test]
fn a_set_argument_evaluates_to_the_key_and_the_named_fields_in_the_ordinary_vm() {
    use exact_plan::Value;

    let source = include_str!("../corpus/origin-collection-set.contract")
        .replace("  title: string\n", "  title: string\n  body: string\n")
        .replace("Note(title=draft)", "Note(title=draft, body=draft)");
    let opened = set_plan(&source);
    let plan = opened.plan();
    let (_, site) = set_site(&opened);
    assert_eq!(opened.set_fields(site), Some(vec![1]));
    let mut slots: Vec<_> = plan.slots.iter().map(|_| Value::Unit).collect();
    let draft = plan
        .slots
        .iter()
        .position(|slot| plan.str(slot.name) == "draft")
        .unwrap();
    slots[draft] = Value::str("captured draft");
    let row = Value::record(vec![
        Value::str("target"),
        Value::str("old title"),
        Value::str("old body"),
    ]);
    // The key, then the title: the body is not carried.
    assert_eq!(
        eval_bare(plan, site.argument, &slots, std::slice::from_ref(&row)),
        Ok(Value::record(vec![
            Value::str("target"),
            Value::str("captured draft")
        ]))
    );
}

#[test]
fn admission_proves_a_set_draft_by_its_declared_types_not_its_values() {
    use exact_plan::collection::{Admission, CollectionPlan};
    use exact_plan::{asm::Asm, Code, Value};

    let opened = set_plan(include_str!("../corpus/origin-collection-set.contract"));
    let (mut plan, mut decl) = (opened.plan().clone(), opened.declaration().clone());
    let (at, _) = set_site(&opened);
    // `Number 7; Bool true; Record Note; Return`: `Note` is two strings.
    let mut asm = Asm::new();
    asm.number(7.0).bool(true).record(decl.shape);
    let bytes = asm.finish();
    let code = Code {
        offset: plan.code.len() as u32,
        len: bytes.len() as u32,
    };
    plan.code.to_mut().extend_from_slice(&bytes);
    decl.sites[at].argument = code;
    let envelope = CollectionPlan::encode(&plan, std::slice::from_ref(&decl)).unwrap();
    let admitted = CollectionPlan::decode(&envelope, Admission::Open).unwrap();
    let site = &admitted.declaration().sites[at];
    assert_eq!(admitted.set_fields(site), Some(vec![1]));
    assert_eq!(
        eval_bare(admitted.plan(), site.argument, &[], &[]),
        Ok(Value::record(vec![Value::Number(7.0), Value::Bool(true)]))
    );
}

/// The Notes screen on a row `(title, id, body)` whose save is `set`, as `set` writes it:
/// its key, body and title read the slots `a`, `c` and `b`.
fn key_in_the_middle(set: &str) -> exact_plan::collection::CollectionPlan {
    let source = include_str!("../corpus/origin-collection-set.contract")
        .replace(
            "  id: string\n  title: string\n",
            "  title: string\n  id: string\n  body: string\n",
        )
        .replace(
            "  state draft = \"\"\n",
            "  state draft = \"\"\n  state a = 0\n  state b = 0\n  state c = 0\n",
        )
        .replace("Note(title=draft)", "Note(title=draft, body=draft)")
        .replace("notes.set(n.id, title=draft)", set);
    set_plan(&source)
}

const SET_BODY_THEN_TITLE: &str =
    "notes.set(floor(a).toString(), body=floor(c).toString(), title=floor(b).toString())";

/// The draft a set's argument builds with `a`, `b` and `c` holding 1, 2 and 3, and each
/// slot `traps` names holding a string instead.
fn drafted(
    opened: &exact_plan::collection::CollectionPlan,
    traps: &[&str],
) -> Result<exact_plan::Value, String> {
    use exact_plan::Value;
    let plan = opened.plan();
    let (_, site) = set_site(opened);
    let slot = |name: &str| {
        let mut slots = plan.slots.iter();
        slots.position(|slot| plan.str(slot.name) == name).unwrap()
    };
    let mut slots: Vec<_> = plan.slots.iter().map(|_| Value::Number(0.0)).collect();
    for (name, n) in [("a", 1.0), ("b", 2.0), ("c", 3.0)] {
        slots[slot(name)] = Value::Number(n);
    }
    for name in traps {
        slots[slot(name)] = Value::str("not a number");
    }
    eval_bare(plan, site.argument, &slots, &[]).map_err(|e| format!("{e:?}"))
}

/// The key, then the title and the body in the row's order, each its own value.
fn draft_in_row_order() -> exact_plan::Value {
    use exact_plan::Value;
    Value::record(vec![Value::str("1"), Value::str("2"), Value::str("3")])
}

#[test]
fn a_set_evaluates_its_values_in_the_row_order_as_a_record_literal_does() {
    // The row is (title, id, body); the set writes its body before its title.
    let opened = key_in_the_middle(SET_BODY_THEN_TITLE);
    let (_, site) = set_site(&opened);
    assert_eq!(opened.set_fields(site), Some(vec![0, 2]));
    assert_eq!(drafted(&opened, &[]), Ok(draft_in_row_order()));
    // `floor` of a string traps: each of `traps` holds one.
    let run = |traps: &[&str]| drafted(&opened, traps);
    let (key, title, body) = (run(&["a"]), run(&["b"]), run(&["c"]));
    assert!(key.is_err() && title.is_err() && body.is_err());
    assert!(key != title && title != body && key != body);
    // Row order: the title's refusal is the one the author sees.
    assert_eq!(run(&["a", "b", "c"]), title);
    assert_eq!(run(&["a", "c"]), key);
}

/// Seed: the title's and the body's values exchanged in the source. The draft the same
/// check reads is not the one in row order.
#[test]
fn seeded_set_whose_values_are_exchanged_is_refused_by_the_same_draft() {
    let exchanged = SET_BODY_THEN_TITLE
        .replace("body=floor(c)", "body=floor(b)")
        .replace("title=floor(b)", "title=floor(c)");
    let opened = key_in_the_middle(&exchanged);
    let draft = drafted(&opened, &[]);
    assert!(
        draft.is_ok() && draft != Ok(draft_in_row_order()),
        "{draft:?}"
    );
}
