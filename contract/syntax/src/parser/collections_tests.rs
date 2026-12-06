use super::*;

#[test]
fn the_origin_order_census_admits_the_declared_directions_only() {
    assert_eq!(
        ORDER_DIRECTIONS,
        [(None, false), (Some("asc"), false), (Some("desc"), true)]
    );
    let source = |word: Option<&str>| {
        let suffix = word.map_or_else(String::new, |word| format!(" {word}"));
        format!("collection items: Item key id origin\n  order (name{suffix})\n")
    };
    for &(word, descending) in ORDER_DIRECTIONS {
        let file = crate::parse(&source(word)).unwrap();
        let decl = &file.collections()[0];
        assert_eq!((decl.order.as_str(), decl.descending), ("name", descending));
    }
    let error = crate::parse(&source(Some("down"))).unwrap_err();
    assert_eq!(error.id, "syntax-collection-order-field-count");

    let seeded = &[(None, false), (Some("asc"), false), (Some("down"), true)];
    let written = source(Some("desc"));
    let mut parser = Parser::for_file(crate::Lexer::tokenize(&written, 1).unwrap(), &written);
    let error = parser.collection(seeded).unwrap_err();
    assert_eq!(error.id, "syntax-collection-order-field-count");
    assert!(error.message.contains("`order (field down)`"));

    let written = source(Some("down"));
    let mut parser = Parser::for_file(crate::Lexer::tokenize(&written, 1).unwrap(), &written);
    parser.collection(seeded).unwrap();
    let decl = &parser.names.collections.as_ref().unwrap().declarations[0];
    assert_eq!((decl.order.as_str(), decl.descending), ("name", true));
}

#[test]
fn the_composite_order_remedy_preserves_both_key_fields() {
    let declaration = "collection items: Item key (id, tag) from get()";
    for direction in ["asc", "desc"] {
        let error =
            crate::parse(&format!("{declaration}\n  order (id, tag {direction})\n")).unwrap_err();
        assert_eq!(error.id, "syntax-collection-order-key", "{direction}");
        let remedy = error.message.split('`').nth(1).unwrap();
        assert_eq!(remedy, "order (id, tag)");
        crate::parse(&format!("{declaration}\n  {remedy}\n")).unwrap();
    }
}

// Each row's example parses to that form alone, with its word written where the parser reads it.
fn census(rows: &[(CollectionForm, &str)]) -> Vec<String> {
    let mut failures = Vec::new();
    for &(form, example) in rows {
        match crate::parse(example) {
            Err(error) => failures.push(format!("{form:?}: {}", error.message)),
            Ok(file) => {
                let forms = file.collections()[0].forms();
                if forms != [form]
                    || !std::iter::once(form.word())
                        .chain(form.tail().iter().copied())
                        .all(|word| example.contains(word))
                {
                    failures.push(format!("{form:?}: its example uses {forms:?}"));
                }
            }
        }
    }
    failures
}

#[test]
fn collection_form_census() {
    let rows: Vec<_> = (CollectionForm::ALL.iter())
        .map(|&form| (form, form.example()))
        .collect();
    assert_eq!(census(&rows), Vec::<String>::new());
    // A new form is a new row: the count moves with its example.
    assert_eq!(rows.len(), 4);
    let flat = "collection items: Item key id from get()\n  order (id)\n";
    assert_eq!(crate::parse(flat).unwrap().collections()[0].forms(), []);
}

#[test]
fn seeded_a_row_whose_example_is_not_its_form_alone_fails_the_census() {
    let both = "collection items: Item key id from get()\n  order served\n  name from \"/a\"\n";
    let origin = "collection items: Item key id origin\n  order served\n";
    let rows = [
        (CollectionForm::MappedField, both),
        (CollectionForm::ServedOrder, origin),
    ];
    assert_eq!(
        census(&rows),
        [
            "MappedField: its example uses [ServedOrder, MappedField]",
            "ServedOrder: order the collection by its key: `order (id)`",
        ]
    );
}

#[test]
fn a_keyword_names_a_field_in_every_served_form() {
    let source = "collection items: Item key (if, id) from get()\n  order (if, id)\n  if from \"/meta/value\"\n";
    let decl = crate::parse(source).unwrap().collections()[0].clone();
    assert_eq!(
        decl.forms(),
        [CollectionForm::CompositeKey, CollectionForm::MappedField]
    );
    assert_eq!(
        (decl.order.as_str(), decl.field_paths[0].field.as_str()),
        ("if", "if")
    );
}

#[test]
fn a_field_mapped_twice_is_refused_at_its_second_mapping() {
    let source = "collection items: Item key id from get()\n  order (id)\n  name from \"/a\"\n  label from \"/b\"\n  name from \"/c\"\n";
    let error = crate::parse(source).unwrap_err();
    assert_eq!(error.id, "syntax-duplicate-declaration");
    assert!(
        error
            .message
            .starts_with("collection field path `name` is declared twice; first declared at 3:"),
        "{}",
        error.message
    );
    assert_eq!(error.span.line, 5, "{error:?}");
}
