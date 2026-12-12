#[test]
fn a_reader_of_a_mutation_failure_selects_its_reply_diagnostic() {
    assert_failure_reader(include_str!(
        "../../../../apps/web-fixture/requests/app.contract"
    ));
}

#[test]
fn a_tail_failure_alone_selects_the_reply_diagnostic() {
    assert_failure_reader(
        r#"type Page = { token: string? }
source feed(c: string?) -> Page:
  url "https://requests.example/feed"
  method "POST"
  body json
component App:
  resource rows = feed(c) pages c: string next p => p.token limit 2
  view:
    text match failureMore(rows) { case some(f) => f.message, case none => "" }
"#,
    );
}

fn assert_failure_reader(source: &str) {
    let plan = contract::compile(source).unwrap();
    let mut links = exact_core_link::DYNAMIC.in_column(exact_core_plan::StyleColumn::Web);
    assert!(links.admit(&plan).unwrap().missing.is_empty());
    let emitted = exact_core_link::emit(&plan).unwrap();
    assert_eq!(
        emitted.contains(".with_pages()"),
        !plan.resource_pages.is_empty()
    );
    assert!(emitted.contains("exact_core_fetch::FAILURE_RECORDS"));
    let paginated = !plan.resource_pages.is_empty();
    assert_eq!(emitted.contains("exact_core_fetch::with_pages("), paginated);
    links.fetches = Some(exact_core_fetch::FETCHES);
    assert_eq!(
        links
            .admit(&plan)
            .unwrap()
            .missing
            .contains_key("fetches.page-unlinked"),
        paginated
    );
    assert!(links
        .admit(&plan)
        .unwrap()
        .missing
        .contains_key("fetches.failure-unlinked"));
}

#[test]
fn a_member_request_selects_its_reconciler() {
    let source = include_str!("../../../../apps/web-fixture/src3-items/app.contract");
    let plan = contract::compile(source).unwrap();
    let mut links = exact_core_link::DYNAMIC.in_column(exact_core_plan::StyleColumn::Web);
    assert!(links.admit(&plan).unwrap().missing.is_empty());
    assert!(exact_core_link::emit(&plan)
        .unwrap()
        .contains(".with_members()"));
    links.data = Some(exact_core_plan::READS);
    assert!(links
        .admit(&plan)
        .unwrap()
        .missing
        .contains_key("resources.members-unlinked"));
}

#[test]
fn ordinary_fetched_windows_omit_the_page_implementation() {
    let plan = contract::compile(
        r#"source feed() -> number[]:
  url "https://requests.example/feed"
component App:
  resource rows = feed() else empty()
  view:
    list virtualized=true estimated-item-height=24 height=96 width=120:
      for i in rows key=i:
        view height=24
"#,
    )
    .unwrap();
    let mask = super::generated_mask(&plan);
    assert_ne!(mask & exact_core_plan::WINDOWS, 0);
    assert_eq!(mask & exact_core_plan::PAGINATED, 0);
    assert!(!exact_core_link::emit(&plan)
        .unwrap()
        .contains(".with_pages()"));
}
