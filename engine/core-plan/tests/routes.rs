use exact_core_eval::routes::Routes;
use exact_plan::Value;
#[test]
fn a_forged_route_keeps_neither_a_duplicate_identity_nor_an_unmatched_url() {
    let p=contract::compile("routes nav\n  tab home \"/\"\n    post \"/p/:id\"\n\ncomponent App\n  view\n    text \"home\"\n").unwrap();
    let routes = Routes::new(&p).unwrap();
    let value = routes.launch("/p/1").unwrap();
    let mut r = routes.router(&value).unwrap();
    assert_eq!(routes.value(&r), value);
    let old = r.tabs[0].stack[1].id;
    r.tabs[0].stack[1].id = r.tabs[0].stack[0].id;
    assert!(routes.router(&routes.value(&r)).is_none());
    r.tabs[0].stack[1].id = old;
    r.tabs[0].stack[1].url = "/undeclared".into();
    assert!(routes.router(&routes.value(&r)).is_none());
    assert!(routes.router(&Value::Unit).is_none());
}

/// A refused launch boots `/` and a refused verb keeps the router; both are
/// journaled with the runner's words, once per commit.
#[test]
fn refused_launch_and_push_are_journaled_as_the_runner_journals_them() {
    let p = contract::compile(
        "routes nav\n  tab home \"/\"\n\ncomponent App\n  state target = \"/nowhere\"\n  state empty = \"\"\n  state answer = push(nav, target)\n  action again\n    answer = push(nav, target)\n  action bad\n    answer = push(nav, target)\n    target = encodeRouteSegment(empty)\n  view\n    text \"home\"\n",
    )
    .unwrap();
    let core = exact_core_link::boot_at(
        &p,
        1,
        Default::default(),
        "/missing",
        0.,
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    assert_eq!(core.journal().len(), 2, "{:?}", core.journal());
    assert!(core.journal().iter().all(|l| l.starts_with("router ")));
    let mut core = core;
    core.action(exact_plan::ActionsId(0), &[]).unwrap();
    assert_eq!(
        core.journal().len(),
        3,
        "a later commit journals its refusal again"
    );
    let refused = core.action(exact_plan::ActionsId(1), &[]).unwrap_err();
    assert!(
        format!("{refused:?}").contains("PathParameter"),
        "{refused:?}"
    );
    assert_eq!(core.journal().len(), 3, "a refused turn journals nothing");
    let home = exact_core_link::boot_at(
        &p,
        2,
        Default::default(),
        "/",
        0.,
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    assert_eq!(core.slot(p.router.unwrap()), home.slot(p.router.unwrap()));
    assert_eq!(home.journal().len(), 1);
}

#[test]
fn build_routes_select_deep_links_and_keep_the_session_router() {
    let p = contract::compile("routes nav\n  tab home \"/\" render=build\n    post \"/p/1\" render=build\n\ncomponent App\n  action home\n    nav = go(nav, \"/\")\n  view\n    text top(nav).url\n").unwrap();
    assert!(exact_core_link::admit(&p).unwrap().missing.is_empty());
    let mut session = exact_core_link::boot_at(
        &p,
        1,
        Default::default(),
        "/p/1",
        0.,
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    assert_eq!(session.reader().node_at(0).unwrap().text, "/p/1");
    session.action(exact_plan::ActionsId(0), &[]).unwrap();
    assert_eq!(session.reader().node_at(0).unwrap().text, "/");
}

thread_local! {
    /// The top URL of each router value the product's check was asked about.
    static ASKED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn top_url(routes: &Routes, value: &Value) -> Option<String> {
    let router = routes.router(value)?;
    let tab = router.tabs.iter().find(|t| t.name == router.tab)?;
    Some(tab.stack.last()?.url.clone())
}

/// A product's router check that records each value it is asked about and refuses a
/// router whose top visit is `/p/2`.
const PRODUCT: exact_core_plan::RouteLinks = exact_core_plan::RouteLinks {
    router: |_, routes, value| {
        let url = top_url(routes, value);
        ASKED.with(|asked| asked.borrow_mut().push(url.clone().unwrap_or_default()));
        url.is_some_and(|url| url != "/p/2")
    },
    ..exact_core_plan::ROUTES
};

type Session = exact_core_plan::Session;

fn booted(
    p: &exact_plan::Plan,
    at: &str,
    routes: exact_core_plan::RouteLinks,
) -> Result<Session, String> {
    let links = exact_core_plan::Links {
        routes: Some(routes),
        ..exact_core_link::DYNAMIC.in_column(exact_core_plan::StyleColumn::Web)
    };
    exact_core_plan::boot_selected(p, 1, Default::default(), at, 0., links)
}

fn top(session: &Session) -> String {
    let (routes, value) = session.route().unwrap();
    top_url(routes, value).unwrap()
}

fn action(p: &exact_plan::Plan, name: &str) -> exact_plan::ActionsId {
    let at = p.actions.iter().position(|r| p.str(r.name) == name);
    exact_plan::ActionsId(at.unwrap() as u32)
}

/// One way a router value enters a session: bring a router whose top visit is the URL
/// into a session of the product, and answer whether it was admitted and the top URL the
/// session then holds (none when no session stands).
type Entry = fn(&exact_plan::Plan, &str) -> (bool, Option<String>);

/// A session of the product open at `/`, with nothing yet asked of its check.
fn home(p: &exact_plan::Plan) -> Session {
    let session = booted(p, "/", PRODUCT).unwrap();
    ASKED.with(|asked| asked.borrow_mut().clear());
    session
}

/// Every place a router value enters a session. The core keeps no session to restore: a
/// restored session is a boot at the location a session held, so it is the first entry
/// again, reached from a location another product's session committed.
const ENTRIES: [(&str, Entry); 5] = [
    ("first open", |p, url| match booted(p, url, PRODUCT) {
        Ok(session) => (true, Some(top(&session))),
        Err(_) => (false, None),
    }),
    ("navigation", |p, url| {
        let mut session = home(p);
        let next = Routes::new(p).unwrap().launch(url).unwrap();
        let admitted = session.set_route(next, None).is_ok();
        (admitted, Some(top(&session)))
    }),
    ("a written router", |p, url| {
        let mut session = home(p);
        let admitted = session.action(action(p, "take"), &[Value::str(url)]);
        (admitted.is_ok(), Some(top(&session)))
    }),
    ("a reply", |p, url| {
        let mut session = home(p);
        session
            .action(action(p, "ask"), &[Value::str(url)])
            .unwrap();
        let [call] = session.take_calls().try_into().ok().expect("one send");
        assert!(ASKED.with(|asked| asked.borrow().is_empty()));
        let admitted = session.settle_work(call.capability, Some(Value::Number(1.)));
        (admitted.is_ok(), Some(top(&session)))
    }),
    ("a restored session", |p, url| {
        let mut kept = booted(p, "/", exact_core_plan::ROUTES).unwrap();
        kept.action(action(p, "take"), &[Value::str(url)]).unwrap();
        ASKED.with(|asked| asked.borrow_mut().clear());
        match booted(p, &top(&kept), PRODUCT) {
            Ok(session) => (true, Some(top(&session))),
            Err(_) => (false, None),
        }
    }),
];

/// A router value enters a session at its first open, by a navigation, by an action's
/// write, by the continuation of a reply and by a restored session's boot, and each of
/// them asks the product's router check about that value before it is installed: the
/// refused one is nowhere committed, and the admitted one is everywhere.
#[test]
fn every_entry_of_a_router_value_passes_the_products_check() {
    let p = contract::compile(
        "routes nav\n  tab home \"/\"\n    post \"/p/:id\"\n\ncomponent App\n  state wanted = \"/\"\n  mutation next as shape number then follow\n  action take(v: string)\n    nav = push(nav, v)\n  action ask(v: string)\n    wanted = v\n    send next = read()\n  action follow\n    nav = push(nav, wanted)\n  view\n    text top(nav).url\n",
    )
    .unwrap();
    for (name, entry) in ENTRIES {
        for (url, admitted) in [("/p/3", true), ("/p/2", false)] {
            ASKED.with(|asked| asked.borrow_mut().clear());
            let (found, then) = entry(&p, url);
            let asked = ASKED.with(|asked| asked.borrow().clone());
            assert!(
                asked.iter().any(|a| a == url),
                "{name} {url}: asked {asked:?}"
            );
            assert_eq!(found, admitted, "{name} {url}");
            let boots = matches!(name, "first open" | "a restored session");
            let kept = (!boots).then(|| "/".to_string());
            let expected = if admitted { Some(url.into()) } else { kept };
            assert_eq!(then, expected, "{name} {url}");
        }
    }
    println!("ROUTER entries checked: {}", ENTRIES.len());
}

#[test]
fn route_font_size_checks_closed_alternatives_for_named_text_styles() {
    use exact_core_link::DYNAMIC;
    use exact_core_plan::{
        guard_calls, names_text_style, Links, StyleColumn, StyleUnit, GUARD_CALLS,
    };

    const CLOSED: Links = Links {
        styles: Some(&StyleUnit {
            bind: Some(exact_core_plan::bind_guarded_style),
            ..*DYNAMIC.styles.unwrap()
        }),
        ..DYNAMIC
    };
    let source = include_str!("fixtures/route-font.contract");
    let cap = r#""min(-exact-body, 19px)""#;
    let inspect = |source: &str| {
        let plan = contract::compile(source).unwrap();
        let missing = CLOSED
            .in_column(StyleColumn::Web)
            .admit_linked::<true, { CLOSED.selection() }>(&plan)
            .unwrap()
            .missing;
        let named = plan
            .bindings
            .iter()
            .any(|b| names_text_style(&plan, &b, DYNAMIC));
        (missing, guard_calls(&plan), named)
    };
    assert_eq!(inspect(source), (Default::default(), GUARD_CALLS, true));
    assert_eq!(
        inspect(&source.replace(cap, r#""18px""#)),
        (Default::default(), GUARD_CALLS, false)
    );
    for seed in [
        source.replace(cap, "top(nav).name"),
        source.replace(
            r#"top(nav).name == "home""#,
            r#"top(nav).name.endsWith("e")"#,
        ),
    ] {
        let (missing, calls, named) = inspect(&seed);
        assert_eq!(
            missing.get("style-binding.computed"),
            Some(&1),
            "{missing:?}"
        );
        assert_eq!(calls, 0, "{seed}");
        assert!(!named, "{seed}");
    }
}
