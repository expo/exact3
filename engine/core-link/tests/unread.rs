//! The admission table's rows with no unit, `content-visibility` and
//! `contain-intrinsic-height`: a product holds a row only where its plan declares it, the
//! dynamic loader holds every one, and nothing reads the literal of either.
use exact_core_plan::{Declaration, Links, StyleColumn, StyleUnit};
use exact_kernel_style::StyleId;
use exact_plan::{BindingsRow, Plan, Value};
use std::cell::RefCell;

/// Each row as an author writes it, with a value, and its ordinal in the kernel schema.
const ROWS: [(&str, &str, StyleId); 2] = [
    ("content-visibility", "auto", StyleId::ContentVisibility),
    (
        "contain-intrinsic-height",
        "auto 36px",
        StyleId::ContainIntrinsicHeight,
    ),
];

/// A painted box that carries `declaration`.
fn page(declaration: &str) -> Plan {
    let source = format!(
        "component App\n  view\n    view height=24 background-color=\"Canvas\"{declaration}\n      text \"a\"\n"
    );
    let plan = contract::compile(&source).unwrap_or_else(|e| panic!("{declaration}: {e:?}"));
    Plan::decode(&plan.encode()).unwrap()
}

fn key(name: &str) -> String {
    format!("style.{}", name.replace('-', "_"))
}

thread_local! {
    /// The style ordinal of each binding the counting parser was asked about.
    static ASKED: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
}

/// The dynamic loader's parser, which records each binding it is asked about.
fn counting(p: &Plan, b: &BindingsRow, v: &Value) -> Option<Declaration> {
    ASKED.with(|asked| asked.borrow_mut().push(b.id));
    exact_core_link::parse_style(p, b, v)
}

/// The dynamic loader's links with the counting parser.
const COUNTED: Links = Links {
    styles: Some(&StyleUnit {
        parse: counting,
        ..*match exact_core_link::DYNAMIC.styles {
            Some(unit) => unit,
            None => panic!("the dynamic loader links the styles"),
        }
    }),
    ..exact_core_link::DYNAMIC
};

/// The paint walk asks the table whether a row is read before it makes a literal: a
/// session that boots a plan declaring a row with no unit asks its parser about the
/// painted row beside it, and about the row with no unit not once.
#[test]
fn no_parser_is_asked_about_a_row_with_no_unit() {
    for (name, value, id) in ROWS {
        let plan = page(&format!(" {name}=\"{value}\""));
        ASKED.with(|asked| asked.borrow_mut().clear());
        let links = COUNTED.in_column(StyleColumn::Web);
        exact_core_plan::boot_selected(&plan, 7, Default::default(), "/", 0., links).unwrap();
        let asked = ASKED.with(|asked| asked.borrow().clone());
        assert!(
            asked.contains(&(StyleId::BackgroundColor as u16)),
            "{name}: the walk asks about the painted row, {asked:?}"
        );
        let calls = asked.iter().filter(|&&asked| asked == id as u16).count();
        assert_eq!(
            calls, 0,
            "{name}: a parser is asked about a row with no unit"
        );
    }
}

/// The dynamic loader's links with no row with no unit selected: what a product whose
/// plan declares neither is given.
const WITHOUT: Links = Links {
    property_mask: exact_core_plan::PROPERTY_WORDS | exact_core_plan::LISTS,
    ..exact_core_link::DYNAMIC
};

/// A plan that declares a row its product did not select is refused, by the row's key,
/// before anything is mounted: the product's table holds only the rows its links select.
#[test]
fn a_plan_that_declares_an_unselected_row_is_refused_by_its_key() {
    for (name, value, _) in ROWS {
        let plan = page(&format!(" {name}=\"{value}\""));
        let links = WITHOUT.in_column(StyleColumn::Web);
        let admission = links
            .admit_linked::<true, { WITHOUT.selection() }>(&plan)
            .unwrap();
        assert_eq!(
            admission.missing.keys().collect::<Vec<_>>(),
            [&key(name)],
            "{name}: a product that selects no row admits one"
        );
    }
}

/// The product generator selects a row with no unit only for a plan that declares it:
/// the links it emits hold the row's bit, and no other row's.
#[test]
fn the_generator_selects_a_row_only_for_a_plan_that_declares_it() {
    let masks = |declaration: &str| {
        let plan = page(declaration);
        let links = exact_core_link::emit(&plan).unwrap();
        let mask = links
            .lines()
            .find_map(|line| line.trim().strip_prefix("property_mask: "))
            .and_then(|mask| mask.trim_end_matches(',').parse::<u32>().ok())
            .unwrap_or_else(|| panic!("{links}"));
        (mask, exact_core_plan::unread_rows(&plan), links)
    };
    let (bare, none, links) = masks("");
    assert_eq!((bare & exact_core_plan::UNREAD_ROWS, none), (0, 0));
    assert!(!links.contains("_with::<"), "{links}");
    let mut all = 0;
    for (name, value, id) in ROWS {
        let (mask, rows, links) = masks(&format!(" {name}=\"{value}\""));
        assert_eq!(rows.count_ones(), 1, "{name}");
        assert_eq!(rows & exact_core_plan::UNREAD_ROWS, rows, "{name}");
        assert_eq!(mask, bare | rows, "{name}: the mask the generator emits");
        assert_eq!(all & rows, 0, "{name}: a bit of its own");
        all |= rows;
        assert!(exact_core_plan::unread_style(id), "{name}");
        // Each link that walks a node's style bindings is given the same rows.
        let paint = format!("exact_core_plan::paint::fixed_with::<{rows}>()");
        assert!(links.contains(&paint), "{name}: {links}");
    }
    assert_eq!(all, exact_core_plan::UNREAD_ROWS);
    assert!(!exact_core_plan::unread_style(StyleId::BackgroundColor));
}

/// The product of a plan that declares one row: its emitted links are the fixture's, they
/// boot its plan and publish what the plan publishes, and they refuse a plan that
/// declares the other row, which they did not select, by that row's key. An entry
/// compiled without the row refuses it whatever its links say, and the links that select
/// every row admit both.
#[test]
fn a_product_admits_the_row_it_selected_and_refuses_the_other() {
    const LINKS: Links = include!("fixtures/products/unread.expr");
    const SELECT: u32 = LINKS.selection();
    let source = include_str!("fixtures/products/unread.contract");
    let plan = Plan::decode(&contract::compile(source).unwrap().encode()).unwrap();
    let emitted = exact_core_link::emit(&plan).unwrap();
    if let Some(dir) = std::env::var_os("EXACT_CORE_LINK_OUTPUT") {
        std::fs::write(std::path::Path::new(&dir).join("unread.expr"), &emitted).unwrap();
    }
    assert_eq!(emitted, include_str!("fixtures/products/unread.expr"));
    let [(_, _, declared), (other, value, undeclared)] = ROWS;
    let bit = exact_core_plan::unread_rows(&plan);
    assert_eq!(LINKS.property_mask & exact_core_plan::UNREAD_ROWS, bit);
    assert_eq!(SELECT & exact_core_plan::UNREAD_ROWS, bit);
    assert!(exact_core_plan::unread_style(declared) && exact_core_plan::unread_style(undeclared));
    let links = LINKS.in_column(StyleColumn::Web);
    let session =
        exact_core_plan::boot_linked::<false, SELECT>(&plan, 7, Default::default(), "/", 0., links)
            .unwrap();
    let reader = session.reader();
    for text in ["head", "shown"] {
        let published = (0..).map_while(|at| reader.node_at(at));
        assert!(
            published.into_iter().any(|node| node.text == text),
            "{text}"
        );
    }
    let foreign = source.replace(
        "content-visibility=\"auto\"",
        &format!("{other}=\"{value}\""),
    );
    let foreign = Plan::decode(&contract::compile(&foreign).unwrap().encode()).unwrap();
    let refused = links.admit_linked::<false, SELECT>(&foreign).unwrap();
    assert!(
        refused.missing.contains_key(&key(other)),
        "{:?}",
        refused.missing
    );
    let boot = exact_core_plan::boot_linked::<false, SELECT>(
        &foreign,
        7,
        Default::default(),
        "/",
        0.,
        links,
    );
    assert!(boot.err().is_some_and(|e| e.contains(&key(other))));
    // The entry's own selection: links that claim a row their entry was not compiled for.
    let claimed = Links {
        property_mask: LINKS.property_mask | exact_core_plan::UNREAD_ROWS,
        ..links
    };
    let refused = claimed.admit_linked::<false, SELECT>(&foreign).unwrap();
    assert!(
        refused.missing.contains_key(&key(other)),
        "{:?}",
        refused.missing
    );
    for plan in [&plan, &foreign] {
        let admitted = exact_core_link::admit(plan).unwrap();
        assert!(admitted.missing.is_empty(), "{:?}", admitted.missing);
    }
}
