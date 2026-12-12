//! `lower-row-lookup` (LLP 1116.016 D4): a row of the app's records that
//! searches another table of them.

const ROW_LOOKUP: &str = "lower-row-lookup";

/// The sites `src` is warned at with `lower-row-lookup`.
fn lookups(src: &str) -> Vec<u32> {
    let (result, warnings) = contract::compile_warned(src);
    if let Err(e) = result {
        panic!("a warning never fails a build: {e}\n{src}");
    }
    warnings
        .iter()
        .filter(|w| w.id == ROW_LOOKUP)
        .map(|w| w.span.line)
        .collect()
}

/// Users and posts, a view at line 11 on.
fn app(view: &str) -> String {
    let view: String = view.lines().map(|l| format!("      {l}\n")).collect();
    format!(
        "type User = {{\n  id: string,\n  name: string,\n}}\ntype Post = {{\n  id: string,\n  userId: string,\n  tags: string[],\n}}\ncomponent App\n  state users = [User(id=\"u\", name=\"One\")]\n  state posts = [Post(id=\"p\", userId=\"u\", tags=[\"a\"])]\n  state categories = [\"a\", \"b\"]\n  view\n    column\n{view}"
    )
}

#[test]
fn a_row_that_searches_another_table_is_named_with_the_join() {
    let src = app(
        "for p in posts key=p.id\n  text (match first(users.filter(u => u.id == p.userId)) { case some(u) => u.name, case none => \"\" })",
    );
    assert_eq!(lookups(&src), [17]);
    let (_, warnings) = contract::compile_warned(&src);
    let w = warnings.iter().find(|w| w.id == ROW_LOOKUP).unwrap();
    assert!(
        w.message
            .starts_with("each row of `posts` searches `users` (`.filter`)")
            && w.message.contains("join it in the data module"),
        "{}",
        w.message
    );
    // A function the roster writes as a call is named as one (LLP 1116.016 §5).
    let sorted =
        app("for p in posts key=p.id\n  text sortBy(users, u => u.name).length.toString()");
    let (_, warnings) = contract::compile_warned(&sorted);
    let w = warnings.iter().find(|w| w.id == ROW_LOOKUP).unwrap();
    assert!(
        w.message
            .starts_with("each row of `posts` searches `users` (`sortBy(…)`)"),
        "{}",
        w.message
    );
    // A nested `for` over the other table walks it in every row too.
    let nested = app("for p in posts key=p.id\n  for u in users key=u.id\n    text u.name");
    assert_eq!(lookups(&nested), [17]);
}

#[test]
fn a_row_s_own_lists_grouping_by_strings_and_lists_of_ids_are_not_named() {
    // The row's own list.
    assert_eq!(
        lookups(&app("for p in posts key=p.id\n  text p.tags.join(\", \")")),
        Vec::<u32>::new()
    );
    // One section per category, its posts filtered by it: grouping by a short key.
    assert_eq!(
        lookups(&app(
            "for c in categories key=c\n  text `${posts.filter(p => p.tags.includes(c)).length}`"
        )),
        Vec::<u32>::new()
    );
    // A list of strings is a set of choices or ids, not a table.
    assert_eq!(
        lookups(&app(
            "for p in posts key=p.id\n  text (categories.includes(p.id) ? \"★\" : \"\")"
        )),
        Vec::<u32>::new()
    );
    // Outside any row, the same search is one evaluation.
    assert_eq!(
        lookups(&app(
            "text `${users.filter(u => u.name == \"One\").length}`"
        )),
        Vec::<u32>::new()
    );
}

#[test]
fn a_router_s_tabs_are_screens_not_rows() {
    let src = "type User = {\n  id: string,\n}\nroutes nav:\n  tab feed \"/\"\n  tab me \"/me\"\ncomponent App:\n  state users = [User(id=\"u\")]\n  view:\n    main:\n      for t in nav.tabs key=t.name:\n        text `${users.filter(u => u.id == t.name).length}`\n";
    assert_eq!(lookups(src), Vec::<u32>::new());
}

/// `lower-key-position` (LLP 1142 D6, LLP 1156.005 D2): a key that reads the
/// row's position, over rows that hold something to follow.
#[test]
fn a_key_that_reads_the_position_is_named_and_one_that_shadows_it_is_not() {
    let keyed = |view: &str| -> Vec<u32> {
        let (result, warnings) = contract::compile_warned(&app(view));
        assert!(result.is_ok(), "a warning never fails a build: {result:?}");
        warnings
            .iter()
            .filter(|w| w.id == "lower-key-position")
            .map(|w| w.span.line)
            .collect()
    };
    let field = "  input value=p.id aria-label=\"Post\"";
    assert_eq!(keyed(&format!("for p, i in posts key=i\n{field}")), [16]);
    assert_eq!(
        keyed(&format!(
            "for p, i in posts key=`${{p.userId}}-${{i}}`\n{field}"
        )),
        [16]
    );
    assert!(keyed(&format!("for p, i in posts key=p.id\n{field}")).is_empty());
    let (_, warnings) =
        contract::compile_warned(&app(&format!("for p, i in posts key=i\n{field}")));
    let w = warnings
        .iter()
        .find(|w| w.id == "lower-key-position")
        .unwrap();
    assert!(
        w.message
            .starts_with("this key reads `i`, the row's position"),
        "{}",
        w.message
    );
}

/// A row of text, images and boxes keeps nothing of its own, so its position
/// may be its items' only identity (a waveform's bars over repeated values).
/// Motion, a scroll offset, a Tab stop or a handler, written on the element
/// or through its class, is something to follow.
#[test]
fn a_position_key_over_rows_that_hold_nothing_is_not_named() {
    let keyed = |view: &str| -> usize {
        let src = format!("style moving\n  transition=\"opacity 0.2s\"\n{}", app(view));
        let (result, warnings) = contract::compile_warned(&src);
        assert!(result.is_ok(), "a warning never fails a build: {result:?}");
        warnings
            .iter()
            .filter(|w| w.id == "lower-key-position")
            .count()
    };
    assert_eq!(keyed("for p, i in posts key=i\n  row\n    text p.id"), 0);
    assert_eq!(
        keyed("for c, i in categories key=i\n  view height=8 width=2"),
        0
    );
    assert_eq!(
        keyed("for p, i in posts key=i\n  row transition=\"opacity 0.2s\"\n    text p.id"),
        1
    );
    assert_eq!(
        keyed("for p, i in posts key=i\n  row class=moving\n    text p.id"),
        1
    );
    assert_eq!(
        keyed("for p, i in posts key=i\n  row overflow=\"scroll\"\n    text p.id"),
        1
    );
    assert_eq!(
        keyed("for p, i in posts key=i\n  row tabindex=0\n    text p.id"),
        1
    );
    assert_eq!(
        keyed("for p, i in posts key=i\n  row -exact-layout-transition=\"-exact-spring(240, 26, 1)\"\n    text p.id"),
        1
    );
}

/// A handler under its DOM name (`keydown`, whose event is the key's) is
/// something to follow, as one under the event's own name is.
#[test]
fn a_position_key_over_rows_with_a_dom_named_handler_is_named() {
    let keyed = |row: &str| -> Vec<u32> {
        let src = format!("component App\n  state items = [\"a\", \"b\"]\n  action hear(k: string)\n  view\n    column\n      for item, i in items key=i\n        {row}\n          text item\n");
        let (result, warnings) = contract::compile_warned(&src);
        assert!(result.is_ok(), "a warning never fails a build: {result:?}");
        warnings
            .iter()
            .filter(|w| w.id == "lower-key-position")
            .map(|w| w.span.line)
            .collect()
    };
    assert_eq!(keyed("row keydown=hear"), [6]);
    assert_eq!(keyed("row keyup=hear"), [6]);
    assert!(keyed("row").is_empty());
}

/// `lower-row-own-list` (LLP 1017.003 D3): a row whose binding walks the
/// list its own `for` iterates, directly or through a `fn`, does work that
/// grows with the list in every row, and past the list-step bound that
/// binding is unset.
#[test]
fn a_row_that_walks_its_own_list_is_named() {
    let own = |src: &str| -> Vec<u32> {
        let (result, warnings) = contract::compile_warned(src);
        assert!(result.is_ok(), "a warning never fails a build: {src}");
        warnings
            .iter()
            .filter(|w| w.id == "lower-row-own-list")
            .map(|w| w.span.line)
            .collect()
    };
    let src = app("for p in posts key=p.id\n  text `${posts.map(q => q.id).indexOf(p.id)}`");
    assert_eq!(own(&src), [17]);
    let (_, warnings) = contract::compile_warned(&src);
    let w = warnings
        .iter()
        .find(|w| w.id == "lower-row-own-list")
        .unwrap();
    assert!(
        w.message
            .starts_with("each row of `posts` walks `posts` (`.map`)")
            && w.message.contains("65,536"),
        "{}",
        w.message
    );
    // Not also `lower-row-lookup`, which names another list.
    assert!(warnings.iter().all(|w| w.id != "lower-row-lookup"));
    // Through a `fn` that walks its parameter, as a prefix's length does.
    let through = "type Token = {\n  id: string,\n  text: string,\n}\nfn before(ts: Token[], id: string) -> number = ts.slice(0, max(0, ts.map(t => t.id).indexOf(id))).map(t => t.text).join(\"\").length\ncomponent App:\n  state tokens = [Token(id=\"a\", text=\"x\")]\n  view:\n    column:\n      for t in tokens key=t.id:\n        text `${before(tokens, t.id)}`\n";
    assert_eq!(own(through), [11]);
    // Four calls reach the walk, five do not. Reuse must preserve each site
    // and argument position even when the deeper call asks first.
    let chain = r#"type T = { id: string }
fn w1(xs: T[]) -> number = xs.map(x => x.id).length
fn w2(xs: T[]) -> number = w1(xs)
fn w3(xs: T[]) -> number = w2(xs)
fn w4(xs: T[], ys: T[]) -> number = w3(xs) + ys.length
fn w5(xs: T[]) -> number = w4(xs, xs)
component App:
  state a = [T(id="a")]
  state b = [T(id="b")]
  view:
    column:
      for t in a key=t.id:
        text `${w5(a)}`
        text `${w4(a, b)}`
        text `${w4(b, a)}`
        text `${w4(a, b)}`
"#;
    assert_eq!(own(chain), [14, 16]);
    // Through a component's prop.
    let prop = "type Token = {\n  id: string,\n  text: string,\n}\nfn before(ts: Token[], id: string) -> number = ts.map(t => t.id).indexOf(id)\ncomponent App:\n  state tokens = [Token(id=\"a\", text=\"x\")]\n  view:\n    column:\n      for t in tokens key=t.id:\n        Marked(value=t.text, at=before(tokens, t.id))\ncomponent Marked:\n  props:\n    value: string\n    at: number\n  view:\n    text `${value} ${at}`\n";
    assert_eq!(own(prop).len(), 1, "{prop}");
    // A row's own lists, another list (`lower-row-lookup`'s) and the walk outside any row are not.
    assert!(own(&app("for p in posts key=p.id\n  text p.tags.join(\", \")")).is_empty());
    assert!(own(&app(
        "for p in posts key=p.id\n  text `${users.map(u => u.id).length}`"
    ))
    .is_empty());
    assert!(own(&app("text `${posts.map(q => q.id).length}`")).is_empty());
    // A list of strings is most often a short set of choices.
    assert!(own(&app(
        "for c in categories key=c\n  text `${categories.indexOf(c)}`"
    ))
    .is_empty());
    // A row variable that shadows the list's name reads another list.
    assert!(own(&app(
        "for posts in [posts] key=posts.length\n  text `${posts.length}`"
    ))
    .is_empty());
}
