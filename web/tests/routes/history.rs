const _: &str = include_str!("../../ratchets/history_restoration.toml");
use super::{generate, recorded};
#[test]
fn routed_history_fixture_publishes() {
    history_fixture(true);
}
#[test]
#[ignore = "publishes the history matrix for the browser assertions"]
fn publish_history_fixture() {
    history_fixture(false);
}
fn history_fixture(prices: bool) {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("app.json"),
        include_str!("history-app.json"),
    )
    .unwrap();
    std::fs::write(
        temp.path().join("app.contract"),
        include_str!("history.contract"),
    )
    .unwrap();
    for development in [false, true] {
        let out = std::env::var_os("EXACT_HISTORY_CASES")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| temp.path().join("cases"))
            .join(if development { "dev" } else { "release" });
        let built = exact_static_web::build(&exact_static_web::Build {
            app: temp.path().into(),
            out,
            development,
            fragment: None,
        });
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
        if prices && !development {
            let limits: toml::Value = recorded::ratchets();
            let page = built.result["files"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["file"] == "index.html")
                .unwrap();
            println!("HISTORY_FIXTURE_BYTES={page}");
            for key in ["raw", "brotli"] {
                let limit = limits["history_restoration"][key].as_integer().unwrap() as u64;
                let accepts = |size| size <= limit;
                assert!(accepts(page[key].as_u64().unwrap()), "{key}: {page}");
                assert!(!accepts(limit + 1), "byte growth seed");
                assert!(accepts(0));
            }
        }
    }
    std::fs::write(
        temp.path().join("app.contract"),
        r#"routes nav:
  tab home "/":
    product "/products/:id"
    framed "/framed/:id"
  tab other "/other"
type Receipt = {
  quantity: number,
}
source add() -> Receipt:
  url "https://history.example/add"
  method "POST"
component Shop:
  state count = 0
  state quantity = 0
  mutation receipt as shape Receipt then added
  action requestAdd:
    send receipt = add()
  action added:
    match receipt:
      some(answer):
        quantity = answer.quantity
        nav = select(nav, "other")
      none:
        quantity = 0
  action framedPage:
    nav = push(nav, "/framed/a")
  action productPage:
    count = count + 1
    nav = push(nav, "/products/a")
  view:
    main:
      text `${count}`
      if top(nav).name == "product":
        header:
          text "Product" role="heading" testId="product-title"
        button press=requestAdd disabled=pending(receipt) testId="add":
          text "Add"
      else:
        button press=productPage testId="push-product":
          text "Open"
      if nav.tab == "other":
        text `Quantity ${quantity}` testId="quantity"
      button press=framedPage testId="push-framed":
        text "Open framed"
      for e in stack(nav) key=e.id:
        if e.name == "framed":
          column navigationKey=`${e.id}` testId="framed-pane":
            for row in range(128) key=row:
              text `${row}`
      dialog:
        text "Suggestions"
"#,
    )
    .unwrap();
    if let Some(out) = std::env::var_os("EXACT_HISTORY_CASES") {
        for development in [false, true] {
            let built = exact_static_web::build(&exact_static_web::Build {
                app: temp.path().into(),
                out: std::path::Path::new(&out).join(if development {
                    "unframed-dev"
                } else {
                    "unframed-release"
                }),
                development,
                fragment: None,
            });
            assert_eq!(built.exit_code, 0, "{:?}", built.findings);
        }
    }
    let window_source = include_str!("history.contract")
        .replace("scroll height=", "column height=")
        .replace(" overflow=\"auto\"", "");
    std::fs::write(temp.path().join("app.contract"), window_source).unwrap();
    for development in [false, true] {
        let out = std::env::var_os("EXACT_HISTORY_CASES")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| temp.path().join("cases"))
            .join(if development {
                "window"
            } else {
                "window-release"
            });
        let built = exact_static_web::build(&exact_static_web::Build {
            app: temp.path().into(),
            out,
            development,
            fragment: None,
        });
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    }
}

#[test]
fn routed_history_table_matches_the_copied_router() {
    use exact_route::*;
    use serde_json::Value;
    let plan = contract::compile(include_str!("history.contract")).unwrap();
    let table = Table {
        routes: plan
            .routes
            .iter()
            .map(|r| Route {
                name: plan.str(r.name).into(),
                pattern: plan.str(r.pattern).into(),
                parent: r.parent.map(|p| p.0 as usize),
                tab: r.tab,
                notfound: r.notfound,
                allowed_values: plan.route_static_pages(r),
            })
            .collect(),
    };
    table.check().unwrap();
    let cases: Value = serde_json::from_str(include_str!("history-table.json")).unwrap();
    let mut compared = 0;
    for case in cases.as_array().unwrap() {
        let mut router = Router::launch(&table, "/").0;
        // Entry order belongs to the browser; the core defines selection, push and local Back.
        let mut entries = vec![(router.tab.clone(), top(&router).unwrap().url.clone())];
        let mut at = 0usize;
        for row in case[1].as_array().unwrap() {
            let before = router.clone();
            let mut refusal = None;
            if let Some(delta) = row[0].as_i64() {
                let index = at as i64 + delta;
                if index >= 0 && (index as usize) < entries.len() {
                    at = index as usize;
                    let (tab, url) = &entries[at];
                    if router.tab != *tab {
                        (router, refusal) = select(&table, router, tab);
                    }
                    assert!(refusal.is_none());
                    (router, refusal) = go(&table, router, url);
                }
            } else {
                let input = row[0].as_str().unwrap();
                if let Some(tab) = input.strip_prefix("tab-") {
                    (router, refusal) = select(&table, router, tab);
                } else {
                    (router, refusal) = match input {
                        "push-product" => push(&table, router, "/products/a"),
                        "local-back" => back(&table, router),
                        _ => panic!("classify {input}"),
                    };
                }
                if router != before {
                    let state = (router.tab.clone(), top(&router).unwrap().url.clone());
                    if input == "local-back"
                        || input.starts_with("tab-") && router.tab == before.tab
                    {
                        at = entries[..at].iter().rposition(|e| e == &state).unwrap();
                    } else {
                        entries.truncate(at + 1);
                        entries.push(state);
                        at += 1;
                    }
                }
            }
            assert!(refusal.is_none(), "{case}");
            let entry = top(&router).unwrap();
            assert_eq!(
                (&entry.url, &router.tab, &entry.name, entries.len()),
                (
                    &row[1].as_str().unwrap().to_owned(),
                    &row[2].as_str().unwrap().to_owned(),
                    &row[3].as_str().unwrap().to_owned(),
                    row[4].as_u64().unwrap() as usize
                ),
                "{}",
                case[0]
            );
            compared += 1;
        }
    }
    println!(
        "HISTORY_ROUTER_CHECKPOINTS={compared}; browser entry order, reload and cache restore have no core verb"
    );
}

#[test]
fn routed_history_measure_publications() {
    let Some(out) = std::env::var_os("EXACT_HISTORY_MEASURE") else {
        return;
    };
    let out = std::path::PathBuf::from(out);
    for (label, app) in [
        ("hello", "apps/hello"),
        ("root", "apps/web-fixture"),
        ("clock", "apps/web-fixture/clock"),
        ("startup-slots", "apps/web-fixture/turn-startup/slots"),
        ("counter", "apps/web-fixture/counter"),
        ("notes", "apps/notes"),
        ("routes", "apps/web-fixture/routes"),
        ("tabs", "apps/web-fixture/tabs"),
        ("links", "apps/web-fixture/routes/links"),
        ("navigate", "apps/web-fixture/routes/navigate"),
        ("state", "apps/web-fixture/routes/gates"),
        ("startup", "apps/web-fixture/turn-startup/owned-visit"),
        (
            "startup-independent",
            "apps/web-fixture/turn-startup/independent",
        ),
        ("startup-8", "apps/web-fixture/turn-startup/8"),
        ("startup-64", "apps/web-fixture/turn-startup/64"),
    ] {
        let result = exact_static_web::build(&exact_static_web::Build {
            app: generate::root().join(app),
            out: out.join(label),
            development: false,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0, "{:?}", result.findings);
        std::fs::write(
            out.join(label).join("bytes.json"),
            serde_json::to_vec(&result.result).unwrap(),
        )
        .unwrap();
    }
}
