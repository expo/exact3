use contract_syntax::parse;
use contract_types::{check, ComponentTypes, Ty, TypeError};

fn app(body: &str) -> Result<ComponentTypes, TypeError> {
    let src = format!(
        "type Page = {{ end: string?, count: number }}\ncomponent App\n{body}\n  view\n    text \"ok\"\n"
    );
    let file = parse(&src).unwrap();
    Ok(check(&file, |_| false)?.types.components.remove(0))
}

const FEED: &str = "  resource feed = fetch(cursor)
    pages cursor: string
    next page => page.end
    limit 4
    as shape Page";

#[test]
fn source_answers_one_page_and_the_resource_holds_a_bounded_list() {
    let types = app(&format!(
        "{FEED}
  derive canLoad = hasMore(feed) && !capped(feed) && !pendingMore(feed) && !failedMore(feed)
  derive problem = failureMore(feed)
  action advance
    more feed
    retry feed"
    ))
    .unwrap();
    let page = Ty::Record("Page".into());
    assert_eq!(
        types.resources,
        [Ty::BoundedList(Box::new(page.clone()), 4)]
    );
    assert_eq!(
        types.sources["fetch"],
        (vec![Ty::Option(Box::new(Ty::String))], page)
    );
    assert_eq!(
        types.derives,
        [Ty::Bool, Ty::Option(Box::new(Ty::Record("Failure".into())))]
    );
}

#[test]
fn cursor_and_previous_token_are_optional_and_scoped_separately() {
    let offset = FEED
        .replace("string", "number")
        .replace("fetch(cursor)", "fetch(cursor ?? 0)")
        .replace(
            "page => page.end",
            "(page, prev) => some((prev ?? 0) + page.count)",
        );
    assert_eq!(app(&offset).unwrap().sources["fetch"].0, [Ty::Number]);
    let record = FEED
        .replace("cursor: string", "cursor: Page")
        .replace("page.end", "some(page)");
    assert_eq!(
        app(&record).unwrap().sources["fetch"].0,
        [Ty::Option(Box::new(Ty::Record("Page".into())))]
    );
    for (before, after, id) in [
        (
            "cursor: string",
            "cursor: string?",
            "type-resource-pages-cursor",
        ),
        (
            "cursor: string",
            "cursor: string[]",
            "type-resource-pages-cursor",
        ),
        ("page.end", "page.count", "type-resource-pages-next"),
        ("page.end", "some(page.count)", "type-resource-pages-next"),
        ("page.end", "cursor", "type-unknown-name"),
        (
            "limit 4",
            "limit 4\n    when cursor != none",
            "type-unknown-name",
        ),
        (
            "as shape Page",
            "as shape Page\n  derive leak = page",
            "type-unknown-name",
        ),
    ] {
        let result = app(&FEED.replace(before, after));
        assert_eq!(result.unwrap_err().id, id, "{after}");
    }
}

#[test]
fn a_bounded_reply_alone_does_not_enable_tail_controls() {
    let plain = "  resource feed = fetch() as shape Page[4]";
    app(&format!("{plain}\n  action again\n    retry feed")).unwrap();
    for name in [
        "hasMore",
        "capped",
        "pendingMore",
        "failedMore",
        "failureMore",
    ] {
        let result = app(&format!("{plain}\n  derive status = {name}(feed)"));
        assert_eq!(
            result.unwrap_err().id,
            "type-resource-pages-status",
            "{name}"
        );
    }
    let more = app(&format!("{plain}\n  action advance\n    more feed"));
    assert_eq!(more.unwrap_err().id, "type-more-not-paginated");
    let retry = app("  state busy = false\n  action again\n    retry busy");
    assert_eq!(retry.unwrap_err().id, "type-retry-not-resource");
}
