#[test]
fn origin_collection_declaration_parses() {
    let file = contract_syntax::parse(
        "type Note = {\n  id: string,\n}\ncollection notes: Note key id origin:\n  order (id)\ncomponent App:\n  view:\n    text \"ok\"\n",
    )
    .unwrap();
    let [decl] = file.collections() else {
        panic!("expected one collection");
    };
    assert_eq!(
        (
            decl.name.as_str(),
            decl.shape.as_str(),
            decl.key.as_str(),
            decl.order.as_str()
        ),
        ("notes", "Note", "id", "id")
    );
    assert_eq!(decl.origin_span, contract_syntax::Span::at(4, 31, 37, 0));
}

#[test]
fn origin_write_parses_four_point_operations() {
    let file = contract_syntax::parse(
        "type Note = {\n  id: string,\n}\ncollection notes: Note key id origin:\n  order (id)\ncomponent App:\n  state order = \"\"\n  action write(v: string):\n    order = v\n  action edit:\n    write notes.add(Note())\n    write saved = notes.put(Note(id=order))\n    write notes.set(order, id=order)\n    write notes.remove(order)\n    write(order)\n  view:\n    text order\n",
    )
    .unwrap();
    let body = &file.components[0].actions[1].body;
    let calls: Vec<_> = body
        .iter()
        .map(|stmt| match stmt {
            contract_syntax::Stmt::Command { name, .. } => name.as_str(),
            _ => panic!("expected an operation or action call"),
        })
        .collect();
    assert_eq!(
        calls,
        [
            "notes.add",
            "notes.put",
            "notes.set",
            "notes.remove",
            "write"
        ]
    );
    // `set` takes the key, then `name=expression` fields.
    assert!(
        matches!(&body[2], contract_syntax::Stmt::Command { args, .. } if matches!(
            args.as_slice(),
            [contract_syntax::Expr::Ident(key, _), contract_syntax::Expr::NamedArg(field, _, _)]
                if key == "order" && field == "id"
        ))
    );
    use contract_syntax::CollectionOp::{Add, Put, Remove, Set};
    let writes: Vec<_> = file
        .names
        .collection_writes()
        .map(|(at, write)| (*at, write.op))
        .collect();
    assert_eq!(
        writes,
        [
            (body[0].span(), Add),
            (body[1].span(), Put),
            (body[2].span(), Set),
            (body[3].span(), Remove)
        ]
    );
}

#[test]
fn write_retains_view_elements() {
    for line in [
        "write title=label.trim()",
        "write label.trim()",
        "write width=1",
        "write \"value\"",
        "write",
        "write title=\"Hi\"",
    ] {
        for view in [
            format!("component App\n  view\n    {line}\n"),
            format!(
                "component App\n  view\n    text \"ok\"\ncomponent Spare\n  view\n    {line}\n"
            ),
        ] {
            let file = contract_syntax::parse(&view).unwrap_or_else(|e| panic!("{line}: {e}"));
            assert!(matches!(&file.components.last().unwrap().view[0],
                contract_syntax::Node::Element { tag, .. } if tag == "write"));
            assert_eq!(contract_syntax::fmt::format(&view).unwrap(), view);
        }
    }
}

#[test]
fn write_does_not_consume_a_sibling_then() {
    let source = "component App\n  action then\n    print(\"next\")\n  action run\n    write notes.remove(\"a\")\n    then()\n  view\n    text \"ok\"\n";
    let file = contract_syntax::parse(source).unwrap();
    assert!(matches!(&file.components[0].actions[1].body[1],
        contract_syntax::Stmt::Command { name, .. } if name == "then"));
    let error = contract_syntax::parse(&source.replace("then()", "else()")).unwrap_err();
    assert_eq!(error.id, "syntax-expected-name");
    assert!(error.message.contains("reserved"));
}

#[test]
fn write_continuation_remedy_shows_the_result_form() {
    for suffix in [" then done else refused", "\n      then done else refused"] {
        let source = format!("component App\n  action run\n    write notes.remove(\"a\"){suffix}\n  view\n    text \"ok\"\n");
        let error = contract_syntax::parse(&source).unwrap_err();
        assert_eq!(error.id, "syntax-write-continuation");
        assert!(error.message.contains("`write result ="), "{error}");
    }
}

#[test]
fn the_indented_order_keeps_its_direction_and_can_follow_the_repeat() {
    let source = include_str!("../../corpus/origin-collection-order.contract.in");
    let (declarations, component) = source.split_once("component Notes:\n").unwrap();
    let (shape, collection) = declarations
        .split_once("collection notes: Note:\n")
        .unwrap();
    let reordered =
        format!("{shape}component Notes:\n{component}collection notes: Note:\n{collection}");
    let file = contract_syntax::parse(&reordered).unwrap();
    let decl = &file.collections()[0];
    assert_eq!((decl.order.as_str(), decl.descending), ("updatedAt", true));
    assert_eq!(file.names.collection_reads().len(), 1);
    let printed = contract_syntax::fmt::format(&reordered).unwrap();
    assert_eq!(printed, reordered);
}
