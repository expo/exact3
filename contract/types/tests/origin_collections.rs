use contract_syntax::{parse, File};

const DECL: &str = "type Note = {\n  id: string\n  title: string }\ncollection notes: Note key id origin:\n  order (id)\n";

fn app(body: &str) -> File {
    parse(&format!("{DECL}component Notes\n{body}")).unwrap()
}

#[test]
fn origin_result_name_binds_at_the_write() {
    let file = app(
        "  action save\n    write saved = notes.put(Note(id=\"a\", title=\"b\"))\n  view\n    text \"ok\"\n",
    );
    let checked = contract_types::check(&file, |_| false)
        .map_err(|e| e.to_string())
        .unwrap();
    let component = &checked.expanded.root;
    let scope = checked
        .types
        .component_scope(component, &checked.types.components[0]);
    let site = component.actions[0].body[0].span();
    assert_eq!(
        scope.status_ref("saved", component.view[0].span(), &checked.types.shapes),
        Some(contract_types::StatusRef::Write(site))
    );
}

#[test]
fn origin_status_reads_type() {
    use contract_types::Ty;
    let file = app(
        "  action save\n    write saved = notes.put(Note(id=\"a\", title=\"b\"))\n  derive busy = pending(notes) || pending(saved)\n  derive ready = current(notes)\n  derive bad = failed(notes) || failed(saved)\n  derive collectionError = failure(notes)\n  derive writeError = failure(saved)\n  view\n    text \"ok\"\n",
    );
    let checked = contract_types::check(&file, |_| false).unwrap();
    let failure = Ty::Option(Box::new(Ty::Record("Failure".into())));
    assert_eq!(
        checked.types.components[0].derives,
        [Ty::Bool, Ty::Bool, Ty::Bool, failure.clone(), failure]
    );

    let invalid = app(
        "  action save\n    write saved = notes.put(Note(id=\"a\", title=\"b\"))\n  derive ready = current(saved)\n  view\n    text \"ok\"\n",
    );
    let error = contract_types::check(&invalid, |_| false).err().unwrap();
    assert_eq!(
        (
            error.id,
            error.span.line,
            error.span.col,
            error.span.end_col
        ),
        ("type-current-argument", 9, 26, 31)
    );
    assert!(error.message.contains("pending(saved)"));
}

#[test]
fn origin_direct_for_uses_the_declared_key() {
    const WINDOW: &str = "    list virtualized=true height=384 estimated-item-height=48\n      for n in notes\n        text n.title\n";
    let file = app(&format!("  view\n{WINDOW}"));
    let checked = contract_types::check(&file, |_| false).unwrap();
    let [contract_syntax::Node::Element { children, .. }] = checked.expanded.root.view.as_slice()
    else {
        panic!("expected list");
    };
    let [contract_syntax::Node::Each { key, .. }] = children.as_slice() else {
        panic!("expected direct for");
    };
    assert!(matches!(key, contract_syntax::Expr::Member(_, field, _) if field == "id"));

    for (view, line) in [
        ("    text notes\n".to_owned(), 8),
        (WINDOW.replace("virtualized=true", "virtualized=false"), 9),
        (WINDOW.replace("height=384", "height=(384 + 0)"), 9),
        (format!("{WINDOW}{WINDOW}"), 12),
    ] {
        let invalid = app(&format!("  view\n{view}"));
        let error = contract_types::check(&invalid, |_| false).err().unwrap();
        assert_eq!(
            (error.id, error.span.line),
            ("type-collection-window", line)
        );
        assert!(error.message.contains("one windowed list"));
    }
    let shadowed = app(&format!(
        "  state notes = [Note(id=\"a\", title=\"b\")]\n  view\n{WINDOW}"
    ));
    let error = contract_types::check(&shadowed, |_| false).err().unwrap();
    assert_eq!(error.id, "type-collection-window");
    assert!(error.message.contains("shadowing `notes`"));

    let forward = parse(&format!(
        "component Notes\n  view\n{}{DECL}",
        WINDOW
            .replace("for n in notes", "for notes in notes")
            .replace("text n.title", "text notes.title"),
    ))
    .unwrap();
    assert!(contract_types::check(&forward, |_| false).is_ok());
}

#[test]
fn origin_refusals_are_located() {
    const VIEW: &str = "  view\n    text \"ok\"\n";
    let empty = format!("{DECL}component Notes\n{VIEW}");
    let action = |params: &str, statements: &str| {
        format!("{DECL}component Notes\n  action edit{params}\n{statements}{VIEW}")
    };
    for (source, id, line, token, message) in [
        (
            empty.replace("id origin", "id replica"),
            "syntax-collection-authority",
            4,
            "replica",
            "requires `origin`",
        ),
        (
            empty.replace("id origin", "id shared"),
            "syntax-collection-authority",
            4,
            "shared",
            "requires `origin`",
        ),
        (
            empty.replace("  order (id)", "  order (id)\n  order (id)"),
            "syntax-duplicate-declaration",
            6,
            "order",
            "declared twice",
        ),
        (
            empty.replace("order (id)", "order (missing)"),
            "type-collection-order-field",
            5,
            "order",
            "order (id)",
        ),
        (
            empty.replace("  id: string\n", ""),
            "type-collection-key",
            3,
            "id",
            "id: string",
        ),
        (
            empty.replace("id: string", "id: number"),
            "type-collection-key",
            4,
            "id",
            "id: string",
        ),
        (
            action("", "    write notes.add(Note(id=\"a\", title=\"b\"))\n"),
            "type-write-add-key",
            8,
            "id",
            "omit it",
        ),
        (
            action("", "    write notes.put(Note(id=\"a\"))\n"),
            "type-record-missing",
            8,
            "Note(",
            "`title`",
        ),
        (
            format!("{DECL}component Notes\n  view\n    write notes.remove(\"a\")\n{VIEW}"),
            "syntax-write-outside-action",
            8,
            "write",
            "inside an action",
        ),
        (
            action("", "    write notes.remove(\"a\") then done else report\n"),
            "syntax-write-continuation",
            8,
            "then",
            "read a named write",
        ),
        (
            action("", "    write unknown.remove(\"a\")\n"),
            "type-write-target",
            8,
            "unknown",
            "declare the collection in the file",
        ),
        (
            action("", "    write notes.remove(1)\n"),
            "type-write-remove-key",
            8,
            "1",
            "string key",
        ),
        (
            action("(saved: string)", "    write saved = notes.remove(saved)\n"),
            "type-write-result-name",
            8,
            "saved",
            "already visible",
        ),
        (
            action(
                "",
                "    write saved = notes.remove(\"a\")\n    write saved = notes.remove(\"b\")\n",
            ),
            "type-write-result-name",
            9,
            "saved",
            "already names a write",
        ),
    ] {
        let (found, span, text) = match parse(&source) {
            Err(e) => (e.id, e.span, e.message),
            Ok(file) => {
                let e = contract_types::check(&file, |_| false)
                    .err()
                    .expect("expected refusal");
                (e.id, e.span, e.message)
            }
        };
        assert_eq!((found, span.line), (id, line), "{source}\n{text}");
        let authored = source.lines().nth(line as usize - 1).unwrap();
        let col = authored.find(token).unwrap() as u32 + 1;
        assert_eq!(
            span,
            contract_syntax::Span::at(line, col, col + token.trim_end_matches('(').len() as u32, 0),
            "{text}"
        );
        assert!(text.contains(message), "{text}");
    }
}

#[test]
fn contextual_collection_words_keep_their_old_roles() {
    let file = parse(
        "type collection = {\n  key: string }\nfn origin(key: string) -> string = key\ncomponent App\n  state order = collection(key=origin(\"a\"))\n  action write(v: string)\n    order = collection(key=v)\n  action run\n    write(order.key)\n  view\n    text order.key\n",
    )
    .unwrap();
    assert!(file.collections().is_empty());
    assert!(contract_types::check(&file, |_| false).is_ok());

    let file = parse(
        "component App\n  state write = false\n  action run\n    write = write && true\n  view\n    text write testId=\"value\"\n",
    )
    .unwrap();
    assert!(contract_types::check(&file, |_| false).is_ok());
}

fn refusal(file: &File) -> contract_types::TypeError {
    contract_types::check(file, |_| false)
        .err()
        .expect("expected a refusal")
}

const SAVE: &str = "    write saved = notes.remove(\"a\")\n";
const VIEW: &str = "  view\n    text \"ok\"\n";
const WINDOW: &str = "    list virtualized=true height=384 estimated-item-height=48\n      for n in notes\n        text n.title\n";

#[test]
fn origin_window_refuses_a_second_component_instance() {
    for placements in [
        "    Rows()
    Rows()
"
        .to_owned(),
        "    Wrapper()
    Wrapper()
component Wrapper
  view
    Rows()
"
        .to_owned(),
    ] {
        let file = app(&format!(
            "  view
{placements}component Rows
  view
{WINDOW}"
        ));
        let error = refusal(&file);
        assert_eq!(error.id, "type-collection-window");
        let name = placements
            .lines()
            .next()
            .unwrap()
            .trim()
            .trim_end_matches("()");
        assert_eq!(
            (error.span.line, error.span.col, error.span.end_col),
            (9, 5, 5 + name.len() as u32)
        );
        assert!(error.message.contains("8:5"), "{error}");
    }
    let single = app(&format!(
        "  view
    if true
      Rows()
component Rows
  view
{WINDOW}"
    ));
    assert!(contract_types::check(&single, |_| false).is_ok());
}

#[test]
fn origin_window_refuses_placement_in_a_repeat() {
    let file = app(&format!("  view\n    for index in [1, 2] key=index\n      if index > 0\n        Rows()\ncomponent Rows\n  view\n{WINDOW}"));
    let error = refusal(&file);
    assert_eq!(error.id, "type-collection-window");
    assert_eq!((error.span.line, error.span.col), (10, 9));
}

#[test]
fn origin_window_refuses_two_conditional_placements() {
    let file = app(&format!("  state first = true\n  state second = true\n  view\n    if first\n      Rows()\n    if second\n      Rows()\ncomponent Rows\n  view\n{WINDOW}"));
    let error = refusal(&file);
    assert_eq!(error.id, "type-collection-window");
    assert_eq!((error.span.line, error.span.col), (13, 7));
    assert!(error.message.contains("11:7"), "{error}");
}

#[test]
fn origin_result_refuses_later_local_bindings() {
    for (body, line, col) in [
        (format!("  action edit\n{SAVE}    let saved = \"x\"\n{VIEW}"), 9, 9),
        (format!("  action edit\n{SAVE}    if true\n      let saved = \"x\"\n{VIEW}"), 10, 11),
        (format!("  action edit\n{SAVE}    let saved = \"x\"\n    if pending(saved)\n      print(saved)\n{VIEW}"), 9, 9),
        (format!("  action edit\n{SAVE}  view\n{}", WINDOW.replace("for n in notes", "for saved in notes").replace("text n.title", "text pending(saved)")), 11, 11),
    ] {
        let error = refusal(&app(&body));
        assert_eq!((error.id, error.span), (
            "type-write-result-name",
            contract_syntax::Span::at(line, col, col + 5, 0),
        ), "{body}\n{error}");
    }
}

#[test]
fn origin_add_requires_a_constructor_without_a_key() {
    for arg in [
        "Note(existing, title=\"changed\")",
        "existing",
        "makeNote()",
        "true ? existing : existing",
        "Note(id=\"a\", title=\"b\")",
    ] {
        let source = format!("{DECL}fn makeNote() -> Note = Note(id=\"a\", title=\"b\")\ncomponent Notes\n  action edit(existing: Note)\n    write notes.add({arg})\n{VIEW}");
        let file = parse(&source).unwrap();
        let error = refusal(&file);
        assert_eq!(error.id, "type-write-add-key", "{arg}: {error}");
        assert_eq!(error.span.line, 9);
        assert!(error.message.contains("`put`"), "{arg}: {error}");
    }
}

#[test]
fn origin_write_names_the_declaration_that_shadows_its_target() {
    for (component, action, write_line, col, kind, declaration) in [
        ("  state notes = \"\"\n", "  action edit\n    write notes.remove(\"a\")\n", 9, 11, "state", "7:9"),
        ("", "  action edit(notes: string)\n    write notes.remove(\"a\")\n", 8, 11, "parameter", "7:15"),
        ("", "  action edit\n    let notes = \"\"\n    write notes.remove(\"a\")\n", 9, 11, "local", "8:9"),
        ("", "  action edit\n    match some(\"a\")\n      case some(notes)\n        write notes.remove(\"a\")\n      case none\n        print(\"none\")\n", 10, 15, "local", "9:17"),
    ] {
        let error = refusal(&app(&format!("{component}{action}{VIEW}")));
        assert_eq!((error.id, error.span), ("type-write-target", contract_syntax::Span::at(write_line, col, col + 5, 0)));
        assert!(error.message.contains(&format!("{kind} `notes` at {declaration} hides the collection `notes`")), "{error}");
    }
}

#[test]
fn view_write_requires_a_local_collection_and_a_point_operation() {
    for line in [
        "write notes.remove(\"a\")",
        "write saved=notes.remove(\"a\")",
    ] {
        let view = format!("component Notes\n  view\n    {line}\n");
        for (source, line) in [(format!("{DECL}{view}"), 8), (format!("{view}{DECL}"), 3)] {
            let (id, at) = match parse(&source) {
                Ok(file) => {
                    let error = refusal(&file);
                    (error.id, error.span)
                }
                Err(error) => (error.id, error.span),
            };
            assert_eq!(
                (id, at),
                (
                    "syntax-write-outside-action",
                    contract_syntax::Span::at(line, 5, 10, 0)
                )
            );
        }
        assert_eq!(parse(&view).unwrap_err().id, "syntax-method-call");
    }
    for line in [
        "write title=label.trim()",
        "write label.trim()",
        "write title=label.remove(\"a\")",
        "write notes.trim()",
        "write \"text\" notes.remove(\"a\")",
        "write title=\"text\" next=notes.remove(\"a\")",
    ] {
        let source =
            format!("{DECL}component Notes\n  state label = \" example \"\n  view\n    {line}\n");
        match parse(&source) {
            Err(error) => assert_ne!(error.id, "syntax-write-outside-action", "{line}: {error}"),
            Ok(file) => {
                if let Err(error) = contract_types::check(&file, |_| false) {
                    assert_ne!(error.id, "syntax-write-outside-action", "{line}: {error}");
                }
            }
        }
    }
}

#[test]
fn origin_collection_refuses_a_second_declaration() {
    let file = parse(&format!(
        "{DECL}collection archive: Note key id origin\n  order (id)\ncomponent App\n{VIEW}"
    ))
    .unwrap();
    let error = refusal(&file);
    assert_eq!((error.id, error.span.line), ("type-collection-count", 6));
    assert!(error.message.contains("`notes` at 4:1"), "{error}");
    assert!(error.message.contains("`archive`"), "{error}");
}

#[test]
fn origin_window_counts_exclusive_slot_arms_once() {
    for arms in [
        "    if true\n      children\n    else\n      children\n",
        "    match some(true)\n      case some(value)\n        children\n      case none\n        children\n",
    ] {
        let file = app(&format!(
            "  view\n    Frame()\n      Rows()\ncomponent Frame\n  slot\n  view\n{arms}component Rows\n  view\n{WINDOW}"
        ));
        assert!(contract_types::check(&file, |_| false).is_ok(), "{arms}");
    }
}

#[test]
fn origin_window_names_the_slot_that_renders_one_child_twice() {
    let file = app(&format!(
        "  view\n    Frame()\n      Rows()\ncomponent Frame\n  slot\n  view\n    children\n    children\ncomponent Rows\n  view\n{WINDOW}"
    ));
    let error = refusal(&file);
    assert_eq!(
        (error.id, error.span.line, error.span.col),
        ("type-collection-window", 9, 7)
    );
    assert!(
        error.message.contains("`Frame`") && error.message.contains("slot"),
        "{error}"
    );
}

#[test]
fn origin_result_refuses_shadowing_binders() {
    let action = |body: &str| format!("  action edit\n{body}{VIEW}");
    let layout = |before: bool, binder: &str| {
        if before {
            format!("{binder}{SAVE}")
        } else {
            format!("{SAVE}{binder}")
        }
    };
    let let_binding = "    let saved = \"x\"\n";
    let nested = "    if true\n      let saved = \"x\"\n";
    let case = "    match some(\"x\")\n      case some(saved)\n        copyText(saved)\n      case none\n        copyText(\"none\")\n";
    let action_parameter = format!("  action edit(saved: string)\n{SAVE}{VIEW}");
    let view_for = "    for saved, index in [1] key=index\n      text saved\n";
    let view_index = "    for item, saved in [1] key=saved\n      text item\n";
    let view_case = "    match some(\"x\")\n      case some(saved)\n        text saved\n      case none\n        text \"none\"\n";
    let resource = "  resource preview = findNote(saved) for saved in [\"a\"] as shape Note\n";
    let mut cases = vec![("action parameter", action_parameter)];
    for before in [true, false] {
        cases.push(("let", action(&layout(before, let_binding))));
        let nested_write = SAVE.replacen("    ", "      ", 1);
        cases.push((
            "nested let",
            action(&if before {
                format!("{nested}{nested_write}")
            } else {
                format!("    if true\n{nested_write}      let saved = \"x\"\n")
            }),
        ));
        cases.push((
            "action option case",
            action(&if before {
                case.replace(
                    "        copyText(saved)\n",
                    &SAVE.replacen("    ", "        ", 1),
                )
            } else {
                format!("{SAVE}{case}")
            }),
        ));
        for (kind, binder) in [
            ("expression option case", "    let value = match some(\"x\") { case some(saved) => saved, case none => \"\" }\n"),
            ("expression enum case", "    let value = match Choice.One(\"x\") { case One(saved) => saved, case Empty => \"\" }\n"),
            ("callback item", "    let value = [1].map((saved) => saved)\n"),
            ("callback index", "    let value = [1].map((item, saved) => saved)\n"),
        ] {
            cases.push((kind, action(&layout(before, binder))));
        }
        let edit = format!("  action edit\n{SAVE}{VIEW}");
        cases.push((
            "resource for item",
            if before {
                format!("{resource}{edit}")
            } else {
                format!("{edit}{resource}")
            },
        ));
        for (kind, binder) in [
            ("view for item", view_for),
            ("view for index", view_index),
            ("view option case", view_case),
        ] {
            let view = format!("  view\n{binder}");
            let edit = format!("  action edit\n{SAVE}");
            cases.push((
                kind,
                if before {
                    format!("{view}{edit}")
                } else {
                    format!("{edit}{view}")
                },
            ));
        }
    }
    let mut failures = Vec::new();
    for (kind, body) in cases {
        let file = parse(&format!(
            "{DECL}enum Choice = One(value: string) | Empty\ncomponent Notes\n{body}"
        ))
        .unwrap_or_else(|error| panic!("{kind}: {error}\n{body}"));
        let distinct = format!(
            "{DECL}enum Choice = One(value: string) | Empty\ncomponent Notes\n{}",
            body.replace("write saved =", "write stored =")
        );
        let distinct = parse(&distinct).unwrap();
        assert!(
            contract_types::check(&distinct, |_| false).is_ok(),
            "{kind}: {body}"
        );
        match contract_types::check(&file, |_| false) {
            Err(error) if error.id == "type-write-result-name" => {
                let source = format!(
                    "{DECL}enum Choice = One(value: string) | Empty\ncomponent Notes\n{body}"
                );
                let line = source.lines().nth(error.span.line as usize - 1).unwrap();
                assert!(line.contains("saved"), "{kind}: {error}");
                assert!(error.message.contains("`saved`"), "{kind}: {error}");
                if !matches!(
                    kind,
                    "expression enum case" | "callback item" | "callback index"
                ) {
                    assert_eq!(
                        &line[error.span.col as usize - 1..error.span.end_col as usize - 1],
                        "saved",
                        "{kind}: {error}"
                    );
                }
            }
            result => failures.push(format!("{kind}: {:?}\n{body}", result.err())),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn function_parameters_and_another_components_locals_keep_their_own_scopes() {
    for function_first in [true, false] {
        let function = "fn label(saved: string) -> string = saved
";
        let component = format!(
            r#"component Notes
  action edit
{SAVE}  view
    text label("ok")
component Spare
  action edit
    let saved = "spare"
  view
    text "ok"
"#
        );
        let source = if function_first {
            format!("{DECL}{function}{component}")
        } else {
            format!("{DECL}{component}{function}")
        };
        let file = parse(&source).unwrap();
        assert!(contract_types::check(&file, |_| false).is_ok());
    }
}

#[test]
fn origin_result_is_in_scope_above_its_action_in_a_component_body() {
    let action = format!("  action edit\n{SAVE}");
    let derive = "  derive busy = pending(saved)\n";
    for body in [
        format!("{derive}{action}{VIEW}"),
        format!("{action}{derive}{VIEW}"),
    ] {
        let file = app(&body);
        let checked = contract_types::check(&file, |_| false).unwrap();
        assert_eq!(
            checked.types.components[0].derives,
            [contract_types::Ty::Bool]
        );
    }
}

#[test]
fn origin_set_refusals_are_located_with_their_remedies() {
    let action =
        |statement: &str| format!("{DECL}component Notes\n  action edit\n    {statement}\n{VIEW}");
    // Each statement, its refusal, the column range of its eighth line, and its remedy.
    for (statement, id, (col, end), remedy) in [
        (
            "write notes.set(\"a\")",
            "type-write-set-field",
            (17, 20),
            "name at least one field for `set` to change: `notes.set(row.id, title=value)`",
        ),
        (
            "write notes.set(\"a\", id=\"b\")",
            "type-write-key-change",
            (26, 28),
            "`set` cannot change the key `id`; `remove` the row and write it again with `add` or `put`",
        ),
        (
            "write notes.set(\"a\", title=\"b\", title=\"c\")",
            "type-record-duplicate",
            (37, 42),
            "`title` is given twice in `set(…)`",
        ),
        (
            "write notes.set(\"a\", body=\"b\")",
            "type-record-unknown-field",
            (26, 30),
            "`Note` has no field `body`; its fields are id, title",
        ),
        (
            "write notes.set(\"a\", title=1)",
            "type-argument",
            (32, 33),
            "field `title` of `Note` is `string`, given `number`",
        ),
        (
            "write notes.set(1, title=\"b\")",
            "type-write-set-key",
            (21, 22),
            "give `set` the row's string key first: `notes.set(row.id, title=value)`",
        ),
        (
            "write notes.set(title=\"b\")",
            "type-write-set-key",
            (21, 26),
            "give `set` the row's string key first",
        ),
        (
            "write notes.set()",
            "type-write-set-key",
            (17, 20),
            "give `set` the row's string key first",
        ),
        (
            "write notes.set(\"a\", \"b\")",
            "type-write-set-field",
            (26, 29),
            "after the key, name each field `set` changes",
        ),
        (
            "write notes.update(\"a\")",
            "syntax-collection-operation",
            (17, 23),
            "use `add`, `put`, `set` or `remove`",
        ),
    ] {
        let source = action(statement);
        let (found, span, text) = match parse(&source) {
            Err(e) => (e.id, e.span, e.message),
            Ok(file) => {
                let e = refusal(&file);
                (e.id, e.span, e.message)
            }
        };
        assert_eq!(found, id, "{statement}: {text}");
        assert_eq!(span, contract_syntax::Span::at(8, col, end, 0), "{statement}: {text}");
        assert!(text.contains(remedy), "{statement}: {text}");
    }
    // A shape whose only field is its key has nothing for `set` to change.
    let key_only = action("write notes.set(\"a\")").replace("\n  title: string", "");
    let e = refusal(&parse(&key_only).unwrap());
    assert_eq!(
        (e.id, e.span, e.message.as_str()),
        (
            "type-write-set-field",
            contract_syntax::Span::at(7, 17, 20, 0),
            "shape `Note` has no field but its key `id` for `set` to change"
        )
    );
    // A collection without `origin` authority is refused at its declaration, before a `set`.
    let replica = action("write notes.set(\"a\", title=\"b\")").replace("id origin", "id replica");
    assert_eq!(
        parse(&replica).unwrap_err().id,
        "syntax-collection-authority"
    );
    let accepted = format!(
        "{DECL}component Notes\n  state draft = \"\"\n  action save(n: Note)\n    write saved = notes.set(n.id, title=draft)\n{VIEW}"
    );
    contract_types::check(&parse(&accepted).unwrap(), |_| false).unwrap();
}

const ROUTED_DECL: &str = "routes nav:\n  list \"/\":\n    note \"/notes/:id\"\n  notfound\ntype Note = {\n  id: string\n  title: string }\ncollection notes: Note key id origin:\n  order (id)\n";

#[test]
fn origin_window_admitted_inside_route_stack_arm() {
    let source = format!(
        r#"{ROUTED_DECL}component Notes
  state searching = false
  view
    main navigationKey=`${{top(nav).id}}`
      for e in stack(nav) key=e.id
        if e.name == "list"
          column navigationKey=`${{e.id}}`
            if searching
              text "Searching"
            else
              list virtualized=true height=480 estimated-item-height=56 testId="notes-list"
                for n in notes
                  row height=56
                    text n.title
        if e.name == "note"
          column navigationKey=`${{e.id}}`
            text e.params.id
"#
    );
    for source in [source.replace("  notfound\n", ""), source] {
        let file = parse(&source).unwrap();
        contract_types::check(&file, |_| false)
            .map_err(|e| e.to_string())
            .unwrap();
    }
}

#[test]
fn origin_window_in_route_arm_refuses_neighbours() {
    let list_window = "list virtualized=true height=480 estimated-item-height=56\n                for n in notes\n                  row height=56\n                    text n.title\n";
    let cases = [
        (
            "ordinary list repeat",
            format!(
                "{ROUTED_DECL}component Notes\n  view\n    for x in [\"a\", \"b\"] key=x\n      column\n        {list_window}"
            ),
            "outside the enclosing repeat",
        ),
        (
            "sibling route arms both live",
            format!(
                "{ROUTED_DECL}component Notes\n  view\n    for e in stack(nav) key=e.id\n      if e.name == \"list\"\n        Rows()\n      if e.name == \"note\"\n        Rows()\ncomponent Rows\n  view\n{WINDOW}"
            ),
            "remove this second placement",
        ),
        (
            "different list visits reach both arms",
            format!(
                "{ROUTED_DECL}component Notes\n  view\n    for e in stack(nav) key=e.id\n      if e.name == \"list\"\n        if e.id == 0\n          Rows()\n        else\n          Rows()\ncomponent Rows\n  view\n{WINDOW}"
            ),
            "remove this second placement",
        ),
        (
            "route guard uses a rebound entry",
            format!(
                "{ROUTED_DECL}component Notes\n  view\n    for e in stack(nav) key=e.id\n      match some(top(nav))\n        case some(e)\n          if e.name == \"list\"\n            Rows()\n        case none\n          text \"Empty\"\ncomponent Rows\n  view\n{WINDOW}"
            ),
            "outside the enclosing repeat",
        ),
        (
            "stack keyed by route name",
            format!(
                "{ROUTED_DECL}component Notes\n  view\n    for e in stack(nav) key=e.name\n      if e.name == \"list\"\n        Rows()\ncomponent Rows\n  view\n{WINDOW}"
            ),
            "outside the enclosing repeat",
        ),
        (
            "window directly in the generated else arm",
            format!(
                "{}component Notes\n  view\n    main navigationKey=`${{top(nav).id}}`\n      for e in stack(nav) key=e.id\n        column navigationKey=`${{e.id}}`\n          Rows()\ncomponent Rows\n  view\n{WINDOW}",
                ROUTED_DECL.replace("  notfound\n", "")
            ),
            "outside the enclosing repeat",
        ),
        (
            "stack repeat without route arm",
            format!(
                "{ROUTED_DECL}component Notes\n  view\n    for e in stack(nav) key=e.id\n      column\n        {list_window}"
            ),
            "outside the enclosing repeat",
        ),
        (
            "else arm of route check",
            format!(
                "{ROUTED_DECL}component Notes\n  view\n    for e in stack(nav) key=e.id\n      if e.name == \"note\"\n        text e.params.id\n      else\n        column\n          {list_window}"
            ),
            "outside the enclosing repeat",
        ),
        (
            "compound route condition",
            format!(
                "{ROUTED_DECL}component Notes\n  view\n    for e in stack(nav) key=e.id\n      if e.name == \"list\" || e.name == \"note\"\n        column\n          {list_window}"
            ),
            "outside the enclosing repeat",
        ),
        (
            "ordinary repeat nested inside route arm",
            format!(
                "{ROUTED_DECL}component Notes\n  view\n    for e in stack(nav) key=e.id\n      if e.name == \"list\"\n        for x in [\"a\"] key=x\n          column\n            {list_window}"
            ),
            "outside the enclosing repeat",
        ),
        (
            "tab stack repeat",
            format!(
                "routes nav\n  tab list \"/\"\n    note \"/notes/:id\"\n  notfound\n{DECL}component Notes\n  view\n    for t in nav.tabs key=t.name\n      for e in t.stack key=e.id\n        if e.name == \"list\"\n          column\n            {list_window}"
            ),
            "outside the enclosing repeat",
        ),
    ];
    let mut failures = Vec::new();
    for (label, source, snippet) in cases {
        let file = parse(&source).unwrap_or_else(|e| panic!("{label}: parse failed: {e}"));
        match contract_types::check(&file, |_| false) {
            Err(error)
                if error.id == "type-collection-window" && error.message.contains(snippet) => {}
            Err(error) => failures.push(format!("{label}: expected `{snippet}` in `{error}`")),
            Ok(_) => failures.push(format!("{label}: accepted")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn origin_add_result_id_readable_later_in_same_action() {
    let source = format!(
        r#"{ROUTED_DECL}component Notes
  state newTitle = ""
  state lastId = ""
  derive saving = pending(added)
  derive saveFailed = failed(added)
  action openNote(id)
    nav = push(nav, path("note", id))
  action createNote
    let trimmed = newTitle.trim()
    if trimmed != ""
      write added = notes.add(Note(title=trimmed))
      newTitle = ""
      nav = push(nav, path("note", added.id))
      lastId = added.id
  action createAndPatch
    write patched = notes.add(Note(title="draft"))
    write notes.set(patched.id, title="final")
    openNote(patched.id)
  view
    column
      text lastId
      if saving
        text "saving"
      if saveFailed
        text "failed"
"#
    );
    let file = parse(&source).unwrap();
    contract_types::check(&file, |_| false)
        .map_err(|e| e.to_string())
        .unwrap();
}

#[test]
fn origin_add_result_id_in_lifted_action_ignores_parent_state_type() {
    let source = format!(
        r#"{DECL}component Notes
  state added = false
  view
    Child()
component Child
  action replace
    write added = notes.add(Note(title="new"))
    write notes.remove(added.id)
  view
    button "Replace" press=replace
"#
    );
    contract_types::check(&parse(&source).unwrap(), |_| false).unwrap();
}

#[test]
fn origin_add_result_member_is_id_even_when_the_key_is_slug() {
    let source = r#"type Note = {
  slug: string
  title: string }
collection notes: Note key slug origin
  order (slug)
component Notes
  state lastId = ""
  action add
    write made = notes.add(Note(title="new"))
    lastId = made.id
  view
    text lastId
"#;
    let wrong = source.replace("made.id", "made.slug");
    let positive = contract_types::check(&parse(source).unwrap(), |_| false).map(|_| ());
    let negative = contract_types::check(&parse(&wrong).unwrap(), |_| false).map(|_| ());
    assert!(
        positive.is_ok()
            && negative
                .as_ref()
                .is_err_and(|e| e.id == "type-write-result-value"),
        "id: {positive:?}; slug: {negative:?}"
    );
}

#[test]
fn origin_add_result_id_refuses_other_scopes_and_operations() {
    let cases = [
        (
            "another action",
            format!(
                "{ROUTED_DECL}component Notes\n  state lastId = \"\"\n  action createNote\n    write added = notes.add(Note(title=\"a\"))\n  action other\n    lastId = added.id\n{VIEW}"
            ),
        ),
        (
            "derive",
            format!(
                "{ROUTED_DECL}component Notes\n  action createNote\n    write added = notes.add(Note(title=\"a\"))\n  derive currentId = added.id\n{VIEW}"
            ),
        ),
        (
            "view",
            format!(
                "{ROUTED_DECL}component Notes\n  action createNote\n    write added = notes.add(Note(title=\"a\"))\n  view\n    text added.id\n"
            ),
        ),
        (
            "before write in same action",
            format!(
                "{ROUTED_DECL}component Notes\n  state lastId = \"\"\n  action createNote\n    lastId = added.id\n    write added = notes.add(Note(title=\"a\"))\n{VIEW}"
            ),
        ),
        (
            "inside own add argument",
            format!(
                "{ROUTED_DECL}component Notes\n  action createNote\n    write added = notes.add(Note(title=added.id))\n{VIEW}"
            ),
        ),
        (
            "outside branch that wrote",
            format!(
                "{ROUTED_DECL}component Notes\n  state lastId = \"\"\n  action createNote(ok: bool)\n    if ok\n      write added = notes.add(Note(title=\"a\"))\n    lastId = added.id\n{VIEW}"
            ),
        ),
        (
            "bare write result name",
            format!(
                "{ROUTED_DECL}component Notes\n  state lastId = \"\"\n  action createNote\n    write added = notes.add(Note(title=\"a\"))\n    lastId = added\n{VIEW}"
            ),
        ),
        (
            "non-key field on write result",
            format!(
                "{ROUTED_DECL}component Notes\n  state lastTitle = \"\"\n  action createNote\n    write added = notes.add(Note(title=\"a\"))\n    lastTitle = added.title\n{VIEW}"
            ),
        ),
        (
            "put write result id",
            format!(
                "{ROUTED_DECL}component Notes\n  state lastId = \"\"\n  action save\n    write saved = notes.put(Note(id=\"a\", title=\"b\"))\n    lastId = saved.id\n{VIEW}"
            ),
        ),
        (
            "set write result id",
            format!(
                "{ROUTED_DECL}component Notes\n  state lastId = \"\"\n  action save\n    write saved = notes.set(\"a\", title=\"b\")\n    lastId = saved.id\n{VIEW}"
            ),
        ),
        (
            "remove write result id",
            format!(
                "{ROUTED_DECL}component Notes\n  state lastId = \"\"\n  action del\n    write removed = notes.remove(\"a\")\n    lastId = removed.id\n{VIEW}"
            ),
        ),
        (
            "caller reading helper action write result id",
            format!(
                "{ROUTED_DECL}component Notes\n  state lastId = \"\"\n  action make\n    write added = notes.add(Note(title=\"a\"))\n  action caller\n    make()\n    lastId = added.id\n{VIEW}"
            ),
        ),
    ];
    for (label, source) in cases {
        let file = parse(&source).unwrap_or_else(|e| panic!("{label}: parse failed: {e}"));
        let error = refusal(&file);
        assert_eq!(error.id, "type-write-result-value", "{label}: {error}");
    }
}
