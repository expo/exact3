//! A collection served by a declared source: what lowers, what is refused, and what
//! does not move for a program that declares none.
use contract_lower::{lower_with_collection_port, LowerError, LoweredPlan};
use exact_plan::collection::{
    Admission, CollectionPlan, KEY_ASCENDING, SERVED, SERVED_DIGEST, SERVED_EXTENDED_DIGEST,
    SERVED_ORDER,
};
use exact_plan::TypeKind;

/// The served twin of the origin Notes: a product list whose rows come from `products()`.
const PRODUCTS: &str = r#"shape Product
  id: number
  title: string
source products() as shape Product[]
  url "https://products.example/items"
collection items: Product key id from products()
  order (id)
component App
  view
    column
      if failed(items)
        text "Products are unavailable." role="status"
      if current(items)
        text "Ready" testId="ready"
      list virtualized=true height=384 estimated-item-height=48 testId="items"
        for item in items
          row height=48 testId=`row-${item.id}`
            text item.title
"#;

fn lower(source: &str) -> Result<LoweredPlan, Vec<LowerError>> {
    let file = contract_syntax::parse(source).unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    lower_with_collection_port(&checked, &analysis, None)
}

fn selected(source: &str) -> (CollectionPlan, Vec<u8>) {
    let LoweredPlan::Collection(plan, bytes) = lower(source).unwrap() else {
        panic!("a collection declaration must select an envelope");
    };
    let opened = CollectionPlan::decode_extended(&bytes, Admission::Open).unwrap();
    assert_eq!(opened, plan);
    (opened, bytes)
}

/// Each origin corpus envelope's length, frame digest and SHA-256 prefix, pinned before
/// a served collection was declarable: a program with no served collection keeps its
/// envelope's bytes and digest.
const ORIGIN_ENVELOPES: &str = "\
origin-collection 2574 0xa37941eec83b5cef 16754544c1172f1d
origin-collection-set 2574 0xa37941eec83b5cef 78e5324c61b18ab0
";

fn origin_envelope_rows() -> String {
    use sha2::{Digest, Sha256};
    let mut rows = String::new();
    for name in ["origin-collection", "origin-collection-set"] {
        let path = format!("{}/../corpus/{name}.contract", env!("CARGO_MANIFEST_DIR"));
        let (_, bytes) = selected(&std::fs::read_to_string(path).unwrap());
        let frame = u64::from_le_bytes(bytes[4..12].try_into().unwrap());
        let hash = Sha256::digest(&bytes);
        let prefix: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
        rows.push_str(&format!("{name} {} {frame:#018x} {prefix}\n", bytes.len()));
    }
    rows
}

#[test]
fn origin_envelopes_do_not_move_beside_a_served_authority() {
    let rows = origin_envelope_rows();
    print!("{rows}");
    assert_eq!(rows, ORIGIN_ENVELOPES);
}

#[test]
fn a_served_declaration_lowers_with_its_source() {
    let (opened, bytes) = selected(PRODUCTS);
    let (plan, decl) = (opened.plan(), opened.declaration());
    assert_eq!(decl.authority, SERVED);
    assert_eq!(decl.order, [KEY_ASCENDING]);
    assert!(decl.sites.is_empty());
    let served = decl
        .served
        .as_ref()
        .expect("a served declaration names its source");
    assert_eq!(served.second_key, None);
    assert!(served.field_pointers.is_empty());
    let source = served.source;
    let row = &plan.fetches[source.0 as usize];
    assert_eq!(
        plan.str(plan.sources[row.source.0 as usize].name),
        "products"
    );
    assert_eq!(plan.str(row.url), "https://products.example/items");
    assert_eq!(plan.type_(plan.field(decl.key).ty).kind, TypeKind::Number);
    let frame = u64::from_le_bytes(bytes[4..12].try_into().unwrap());
    assert_eq!(frame, SERVED_DIGEST);
}

/// The first refusal any pass gives `source`, by id and line, or none.
fn refusal(source: &str) -> Option<(&'static str, u32, String)> {
    let at = |id, span: contract_syntax::Span, message: String| Some((id, span.line, message));
    let file = match contract_syntax::parse(source) {
        Ok(file) => file,
        Err(e) => return at(e.id, e.span, e.message),
    };
    let checked = match contract_types::check(&file, contract_lower::tags::style) {
        Ok(checked) => checked,
        Err(e) => return at(e.id, e.span, e.message),
    };
    let analysis = match contract_analyze::check(&checked) {
        Ok(analysis) => analysis,
        Err(e) => return at(e.id, e.span, e.message),
    };
    match lower_with_collection_port(&checked, &analysis, None) {
        Ok(_) => None,
        Err(errors) => {
            let e = &errors[0];
            at(e.id, e.span, e.message.clone())
        }
    }
}

/// `PRODUCTS` with each `(from, to)` replacing text that occurs exactly once.
fn edited(edits: &[(&str, &str)]) -> String {
    let mut source = PRODUCTS.to_owned();
    for (from, to) in edits {
        assert_eq!(source.matches(from).count(), 1, "{from:?} once");
        source = source.replacen(from, to, 1);
    }
    source
}

/// The check: `source` is refused with `id` at `line`.
fn refused_at(source: &str, id: &str, line: u32) -> Result<(), String> {
    match refusal(source) {
        Some((got, at, _)) if got == id && at == line => Ok(()),
        other => Err(format!("{other:?}, not {id} at line {line}")),
    }
}

const ORDER: &str = "  order (id)\n";
const VIEW: &str = "  view\n";

#[test]
fn the_declaration_is_admitted() {
    assert_eq!(refusal(PRODUCTS), None);
}

#[test]
fn per_field_json_pointers_lower_and_refuse_invalid_paths() {
    let source = edited(&[
        (
            "  title: string\n",
            "  title: string\n  tag: option<string>\n",
        ),
        (
            ORDER,
            "  order (id)\n  title from \"/name/first\"\n  tag from \"/labels/0/a~1b~0c\"\n",
        ),
    ]);
    assert_eq!(contract_syntax::fmt::format(&source).unwrap(), source);
    let (opened, bytes) = selected(&source);
    let frame = u64::from_le_bytes(bytes[4..12].try_into().unwrap());
    assert_eq!(frame, SERVED_EXTENDED_DIGEST);
    let served = opened.declaration().served.as_ref().unwrap();
    assert_eq!(
        served.field_pointers,
        vec!["", "/name/first", "/labels/0/a~1b~0c"]
    );

    // Invalid pointer syntax, unknown field, wrong keyword, prefix & kind overlap, origin.
    for bad in ["", "name/first", "/a~2b", "/a~"] {
        let s = edited(&[(ORDER, &format!("  order (id)\n  title from \"{bad}\"\n"))]);
        assert_eq!(
            refused_at(&s, "lower-collection-field-path", 8),
            Ok(()),
            "{bad}"
        );
    }
    let unknown = edited(&[(ORDER, "  order (id)\n  missing from \"/x\"\n")]);
    assert_eq!(
        refused_at(&unknown, "lower-collection-field-path", 8),
        Ok(())
    );
    let at_kw = edited(&[(ORDER, "  order (id)\n  title at \"/x\"\n")]);
    assert_eq!(refused_at(&at_kw, "lower-collection-field-path", 8), Ok(()));
    let dup = edited(&[(
        ORDER,
        "  order (id)\n  title from \"/a\"\n  title from \"/b\"\n",
    )]);
    assert_eq!(refused_at(&dup, "syntax-duplicate-declaration", 9), Ok(()));
    let prefix = edited(&[
        ("  title: string\n", "  title: string\n  sub: string\n"),
        (
            ORDER,
            "  order (id)\n  title from \"/meta\"\n  sub from \"/meta/name\"\n",
        ),
    ]);
    assert_eq!(
        refused_at(&prefix, "lower-collection-field-path", 10),
        Ok(())
    );
    let kind_conflict = edited(&[(ORDER, "  order (id)\n  title from \"/id\"\n")]);
    assert_eq!(
        refused_at(&kind_conflict, "lower-collection-field-path", 8),
        Ok(())
    );
    let on_origin = edited(&[
        ("  id: number\n", "  id: string\n"),
        ("key id from products()", "key id origin"),
        (ORDER, "  order (id)\n  title from \"/x\"\n"),
    ]);
    assert_eq!(
        refused_at(&on_origin, "lower-collection-field-path", 8),
        Ok(())
    );
}

#[test]
fn a_next_page_is_refused_at_its_line() {
    let source = edited(&[(ORDER, "  next \"/next\"\n  order (id)\n")]);
    assert_eq!(refused_at(&source, "lower-collection-next", 7), Ok(()));
    let on_source = edited(&[(
        "  url \"https://products.example/items\"\n",
        "  url \"https://products.example/items\"\n  next \"/next\"\n",
    )]);
    assert_eq!(refused_at(&on_source, "lower-collection-next", 6), Ok(()));
}

#[test]
fn order_served_lowers_for_served_and_is_refused_for_origin() {
    let source = edited(&[(ORDER, "  order served\n")]);
    assert_eq!(contract_syntax::fmt::format(&source).unwrap(), source);
    let (opened, bytes) = selected(&source);
    assert_eq!(opened.declaration().order, [SERVED_ORDER]);
    let frame = u64::from_le_bytes(bytes[4..12].try_into().unwrap());
    assert_eq!(frame, SERVED_EXTENDED_DIGEST);

    let on_origin = edited(&[
        ("  id: number\n", "  id: string\n"),
        ("key id from products()", "key id origin"),
        (ORDER, "  order served\n"),
    ]);
    assert_eq!(
        refused_at(&on_origin, "syntax-collection-order-key", 7),
        Ok(())
    );
}

#[test]
fn composite_key_lowers_and_refuses_malformed_declarations() {
    let source = edited(&[
        ("  id: number\n", "  org: string\n  id: number\n"),
        ("key id from products()", "key (org, id) from products()"),
        (ORDER, "  order (org, id)\n"),
    ]);
    assert_eq!(contract_syntax::fmt::format(&source).unwrap(), source);
    let (opened, bytes) = selected(&source);
    let (plan, decl) = (opened.plan(), opened.declaration());
    let served = decl.served.as_ref().unwrap();
    assert_eq!(plan.str(plan.field(decl.key).name), "org");
    assert_eq!(plan.str(plan.field(served.second_key.unwrap()).name), "id");
    assert_eq!(decl.order, [KEY_ASCENDING]);
    let frame = u64::from_le_bytes(bytes[4..12].try_into().unwrap());
    assert_eq!(frame, SERVED_EXTENDED_DIGEST);

    // Composite key also works with `order served` and forward declaration.
    let served_order = source.replace("  order (org, id)\n", "  order served\n");
    let (opened_served, _) = selected(&served_order);
    assert_eq!(opened_served.declaration().order, [SERVED_ORDER]);

    let single_parens = edited(&[("key id from", "key (id) from")]);
    assert_eq!(
        refused_at(&single_parens, "syntax-collection-key", 6),
        Ok(())
    );
    let dup_key = edited(&[("key id from", "key (id, id) from")]);
    assert_eq!(refused_at(&dup_key, "syntax-collection-key", 6), Ok(()));
    let three_keys = edited(&[
        ("  id: number\n", "  org: string\n  id: number\n"),
        ("key id from", "key (org, id, title) from"),
    ]);
    assert_eq!(refused_at(&three_keys, "syntax-collection-key", 7), Ok(()));
    let wrong_order = source.replace("  order (org, id)\n", "  order (id, org)\n");
    assert_eq!(
        refused_at(&wrong_order, "syntax-collection-order-key", 8),
        Ok(())
    );
    let one_order = source.replace("  order (org, id)\n", "  order (org)\n");
    assert_eq!(
        refused_at(&one_order, "syntax-collection-order-key", 8),
        Ok(())
    );
    let on_origin = source.replace("from products()", "origin");
    assert_eq!(refused_at(&on_origin, "type-collection-key", 7), Ok(()));
}

/// The window's key over a two-field key is the compiler's, whatever the app declares: an
/// app function named as a library call the key is made of changes nothing, and admission
/// takes the window.
#[test]
fn an_app_function_cannot_capture_the_composite_key() {
    let source = edited(&[
        (
            "  id: number
",
            "  org: string
  id: number
",
        ),
        ("key id from products()", "key (org, id) from products()"),
        (ORDER, "  order (org, id)\n"),
    ]);
    let (bare, _) = selected(&source);
    let component = "component App\n";
    assert_eq!(source.matches(component).count(), 1);
    for shadow in [
        "fn length(s: string): number = 0\n",
        "fn toString(n: number): string = \"n\"\n",
    ] {
        let shadowed = source.replace(component, &format!("{shadow}{component}"));
        let (opened, _) = selected(&shadowed);
        let key = |plan: &CollectionPlan| {
            let region = plan.plan().regions.iter().last().unwrap();
            plan.plan().code(region.key).to_vec()
        };
        assert_eq!(key(&opened), key(&bare), "{shadow}");
    }
}

#[test]
fn refreshing_a_served_collection_is_refused_at_the_statement() {
    let source = edited(&[(VIEW, "  action again\n    refresh items\n  view\n")]);
    assert_eq!(refused_at(&source, "lower-collection-refresh", 10), Ok(()));
}

/// A mutation's `refreshes` naming the collection is refused at the name, as naming any
/// name that is not a resource is.
#[test]
fn a_mutation_refreshing_a_served_collection_is_refused_at_the_name() {
    let source = edited(&[(
        VIEW,
        "  mutation saved as shape Product refreshes items\n  view\n",
    )]);
    assert_eq!(
        refused_at(&source, "type-refreshes-not-resource", 9),
        Ok(())
    );
}

#[test]
fn a_key_that_is_optional_or_no_field_is_refused_at_the_key() {
    let optional = edited(&[("  id: number\n", "  id: option<number>\n")]);
    assert_eq!(refused_at(&optional, "lower-collection-key", 6), Ok(()));
    let absent = edited(&[("key id from", "key sku from"), (ORDER, "  order (sku)\n")]);
    assert_eq!(refused_at(&absent, "lower-collection-key", 6), Ok(()));
}

#[test]
fn a_write_to_a_served_collection_is_refused_at_the_write() {
    let source = edited(&[(
        VIEW,
        "  action add\n    write items.add(Product(title=\"x\"))\n  view\n",
    )]);
    assert_eq!(
        refused_at(&source, "lower-collection-served-write", 10),
        Ok(())
    );
}

#[test]
fn a_second_collection_or_an_origin_beside_it_is_refused_at_the_second() {
    let origin = edited(&[(
        ORDER,
        "  order (id)\nshape Note\n  id: string\ncollection notes: Note key id origin\n  order (id)\n",
    )]);
    assert_eq!(refused_at(&origin, "lower-collection-source", 10), Ok(()));
    let unknown = edited(&[("from products()", "from catalog()")]);
    assert_eq!(refused_at(&unknown, "lower-collection-source", 6), Ok(()));
}

#[test]
fn a_source_with_arguments_is_refused_at_the_call() {
    let source = edited(&[("from products()", "from products(1)")]);
    assert_eq!(refused_at(&source, "lower-collection-argument", 6), Ok(()));
}

#[test]
fn a_second_read_of_the_rows_is_refused_at_the_read() {
    let source = edited(&[(
        "      list virtualized=true",
        "      text `${items.length}`\n      list virtualized=true",
    )]);
    let refused = refusal(&source).expect("refused");
    assert_eq!(
        (refused.0, refused.1),
        ("type-collection-window", 15),
        "{refused:?}"
    );
}

#[test]
fn a_nested_record_or_list_field_is_refused_at_the_field() {
    let nested = edited(&[("  title: string\n", "  title: string\n  tags: string[]\n")]);
    assert_eq!(refused_at(&nested, "lower-collection-shape", 4), Ok(()));
    let record = edited(&[(
        "  title: string\n",
        "  title: string\n  price: Price\nshape Price\n  amount: number\n",
    )]);
    assert_eq!(refused_at(&record, "lower-collection-shape", 4), Ok(()));
}

/// The formatter keeps the declaration as written.
#[test]
fn the_formatter_keeps_a_served_declaration() {
    assert_eq!(contract_syntax::fmt::format(PRODUCTS).unwrap(), PRODUCTS);
}

/// A string enum and an id are outside this slice's served fields: each is refused at the
/// field.
#[test]
fn an_enum_or_id_field_is_refused_at_the_field() {
    let enumerated = edited(&[(
        "  title: string\n",
        "  title: string\n  mood: enum<\"calm\", \"loud\">\n",
    )]);
    assert_eq!(refused_at(&enumerated, "lower-collection-shape", 4), Ok(()));
    let id = edited(&[(
        "  title: string\n",
        "  title: string\n  owner: Id<Person>\nshape Person\n  id: string\n",
    )]);
    assert_eq!(refused_at(&id, "lower-collection-shape", 4), Ok(()));
}

/// Seed: a real write to the collection, which the check sees refused when the
/// collection is served, with the served authority taken away (its key a string, so the
/// origin admits it): the write is admitted and the check fails on it.
#[test]
fn seeded_admitted_form_fails_the_check() {
    let written = edited(&[
        ("  id: number\n", "  id: string\n"),
        (
            VIEW,
            "  action add\n    write items.add(Product(title=\"x\"))\n  view\n",
        ),
    ]);
    assert_eq!(
        refused_at(&written, "lower-collection-served-write", 10),
        Ok(())
    );
    let seeded = written.replace("key id from products()", "key id origin");
    assert_ne!(seeded, written, "the authority is replaced");
    let refused = refused_at(&seeded, "lower-collection-served-write", 10).unwrap_err();
    assert!(refused.starts_with("None,"), "admitted: {refused}");
}

#[test]
fn served_graphql_requires_a_named_root_outside_errors() {
    let url = "  url \"https://products.example/items\"\n";
    let pointed = |query: &str, pointer: &str| {
        edited(&[
            (url, &format!("{url}{query}  pointer \"{pointer}\"\n")),
            ("  order (id)\n", "  order served\n"),
        ])
    };
    let query = "  graphql \"query { items { id title } }\"\n";
    for pointer in ["", "/0", "/12/list", "/errors", "/errors/items"] {
        let (id, _, message) = refusal(&pointed(query, pointer)).expect("refuses the GraphQL root");
        assert_eq!(id, "lower-collection-pointer");
        assert!(
            message.contains("products") && message.contains("/data/items"),
            "{message}"
        );
    }
    for (query, pointer) in [(query, "/data/0/items"), ("", "/0")] {
        assert_eq!(refusal(&pointed(query, pointer)), None, "{pointer}");
    }
}

#[test]
fn mapped_fields_admit_field_names_and_bound_pointer_depth() {
    let source = |depth: usize| {
        edited(&[
            ("  title: string", "  if: string"),
            ("            text item.title", "            text \"Item\""),
            (
                "  order (id)\n",
                &format!("  order (id)\n  if from \"{}\"\n", "/x".repeat(depth)),
            ),
        ])
    };
    assert_eq!(refusal(&source(127)), None);
    let (id, _, message) = refusal(&source(128)).expect("refuses excessive depth");
    assert_eq!(id, "lower-collection-field-path");
    assert!(message.contains("127"), "{message}");
}
