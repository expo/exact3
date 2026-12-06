//! A router written by an action through the standard route functions: what each engine
//! commits and publishes, on one plan and one input.
use super::*;

/// One `take` on both engines: each engine's verdicts and the URL it then publishes, and
/// the run's first difference.
fn taken(
    routes: &str,
    lets: &[&str],
    writes: &[&str],
) -> (
    [Result<(Verdict, Verdict), Verdict>; 2],
    [String; 2],
    Option<String>,
) {
    let mut source = format!("{routes}component App\n  action take(v: string)\n");
    for (at, bound) in lets.iter().enumerate() {
        source += &format!("    let r{at} = {bound}\n");
    }
    for write in writes {
        source += &format!("    nav = {write}\n");
    }
    source += "  view\n    text top(nav).url input=take testId=\"take\"\n";
    let plan = Plan::decode(&contract::compile(&source).unwrap().encode()).unwrap();
    let (mut core, mut interim) = engines(&plan).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    let event = script::Event::Type("take".into(), String::new());
    let verdicts = [
        case_input(&mut core, &event),
        case_input(&mut interim, &event),
    ];
    run.checkpoint("take", &mut core, &mut interim);
    let urls = [core.engine.url(), interim.engine.url()];
    (verdicts, urls, run.other)
}

/// An action that assigns the router twice commits its last assignment: a first one the
/// location table refuses is superseded before the commit's check, on both engines. Each
/// router is bound before the first assignment, since an action may not read the router
/// after assigning it.
#[test]
fn a_superseded_router_write_is_not_what_the_commit_checks() {
    let twice = contract::compile(&format!(
        "{}component App\n  action take(v: string)\n    nav = push(nav, \"/p/2#frag\")\n    nav = push(nav, \"/p/3\")\n  view\n    text top(nav).url input=take testId=\"take\"\n",
        World::Routes.prelude()
    ));
    assert_eq!(twice.unwrap_err().id, "analyze-read-after-assign");
    let (verdicts, urls, other) = taken(
        World::Routes.prelude(),
        &["push(nav, \"/p/2#frag\")", "push(nav, \"/p/3\")"],
        &["r0", "r1"],
    );
    assert_eq!(verdicts[1], Ok((Verdict::Queued, Verdict::Accepted)));
    assert_eq!(urls[1], "/p/3");
    assert_eq!(verdicts[0], verdicts[1]);
    assert_eq!(urls[0], urls[1]);
    assert_eq!(other, None);
}

/// The URL an engine publishes for a written router is the location table's canonical
/// one, not the text the action wrote.
#[test]
fn a_written_router_publishes_its_canonical_url() {
    let (verdicts, urls, other) = taken(
        "routes nav\n  tab home \"/\"\n    note \"/notes/:id\"\n\n",
        &[],
        &["push(nav, \"/notes/%31\")"],
    );
    assert_eq!(verdicts[1], Ok((Verdict::Queued, Verdict::Accepted)));
    assert_eq!(urls[1], "/notes/1");
    assert_eq!(verdicts[0], verdicts[1]);
    assert_eq!(urls[0], urls[1]);
    assert_eq!(other, None);
}

/// The router check a product links still decides: an engine adds its location table's
/// check to it and replaces nothing.
#[test]
fn an_engine_keeps_the_router_check_its_product_links() {
    let source = format!(
        "{}component App\n  action take(v: string)\n    nav = push(nav, v)\n  view\n    text top(nav).url input=take testId=\"take\"\n",
        World::Routes.prelude()
    );
    let plan = Plan::decode(&contract::compile(&source).unwrap().encode()).unwrap();
    let product = exact_core_plan::RouteLinks {
        router: |plan, routes, value| {
            (exact_core_plan::ROUTES.router)(plan, routes, value)
                && routes
                    .router(value)
                    .is_some_and(|r| exact_route::top(&r).is_some_and(|top| top.url != "/p/2"))
        },
        ..exact_core_plan::ROUTES
    };
    let links = exact_core_plan::Links {
        routes: Some(product),
        ..exact_core_link::DYNAMIC
    };
    let fresh = || {
        Host::new(
            CoreEngine::selected(&plan, 7, measured(), links).unwrap(),
            &plan,
        )
    };
    // A first open is checked as a navigation is: the refused URL boots nothing.
    let mut unopened = fresh();
    assert!(unopened.engine.open("/p/2").is_err());
    assert_eq!(unopened.engine.url(), "");
    assert!(matches!(
        unopened.engine.open("/p/3").as_deref(),
        Ok("/p/3")
    ));
    let mut core = fresh();
    core.engine.open("/").unwrap();
    assert!(core.engine.open("/p/2").is_err());
    assert_eq!(core.engine.url(), "/");
    for (url, verdict, then) in [
        ("/p/3", Verdict::Accepted, "/p/3"),
        ("/p/2", Verdict::CommitRefused, "/p/3"),
        ("/p/4#frag", Verdict::Accepted, "/p/4#frag"),
        ("/p/5?undeclared=1", Verdict::CommitRefused, "/p/4#frag"),
    ] {
        let event = script::Event::Type("take".into(), url.into());
        assert_eq!(
            case_input(&mut core, &event),
            Ok((Verdict::Queued, verdict)),
            "{url}"
        );
        assert_eq!(core.engine.url(), then, "{url}");
    }
}
