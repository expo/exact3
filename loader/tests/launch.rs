//! The launch set a plan derives equals what `Open` asks (LLP 1162.000 D3). The real side
//! opens each app hostless through the door at a launch URL and takes the work it issued by
//! the end of `Open`; it reads nothing of the derivation. The derived side resolves the plan's
//! rows at the same URL. The two are compared as multisets: a derived request `Open` does not
//! make, or makes fewer times, is a wrong early request; a request `Open` makes that no row
//! derives is a miss, listed with the reason the set gives.
//!
//! A [`walk`] compiles each app once and opens it once at each launch URL; the unchanged
//! derivation and every seed are compared with what those `Open`s issued. The default run walks
//! the [`fixtures`] under a ceiling of [`OPENS`] `Open` calls; the walk over every app under
//! `apps/` is hourly.
use exact_core_engine::{monospace_host, CoreEngine, DEFAULT_VIEWPORT};
use exact_engine_api::Engine;
use exact_loader::{launch::resolve, Request};
use exact_plan::launch_set::{Launch, LaunchRow, LaunchSet};
use exact_plan::{Plan, Value};
use std::path::{Path, PathBuf};

type Resolver = fn(&Plan, &LaunchRow, &str) -> Option<Request>;

/// One request, as both sides spell it: resource, source, origin grant, method, URL, headers,
/// body and whether forced.
type Asked = (
    String,
    String,
    String,
    String,
    String,
    Vec<(String, String)>,
    Vec<u8>,
    bool,
);

/// The door's work names neither its source nor its grant, and no development read lists the
/// grant the runner set on an issued request, so both are read from the plan's row of the
/// resource it is for and a runner that issued under another grant would compare equal.
fn asked<C>(plan: &Plan, w: exact_engine_api::Work<C>) -> Asked {
    let r = plan.resources.iter().find(|r| plan.str(r.name) == w.target);
    let source = r.map_or("", |r| plan.str(r.source));
    let origin = plan.fetch_named(source).map_or("", |f| plan.str(f.origin));
    let (source, origin) = (source.to_string(), origin.to_string());
    (
        w.target, source, origin, w.method, w.url, w.headers, w.body, w.forced,
    )
}

/// Prepare a `Plan` clone for hostless `CoreEngine::new` launch probing without altering any
/// launch-set-relevant route, gate, argument, or declared-fetch behavior. The unmodified `Plan`
/// is always what `LaunchSet::derive` inspects.
fn launch_runtime_plan(plan: &Plan) -> Plan {
    let mut run = plan.clone();
    for route in &mut run.routes {
        if route.render == exact_plan::RenderPolicy::Request {
            route.render = exact_plan::RenderPolicy::Client;
        }
    }
    for handler in &mut run.handlers {
        if handler.event == exact_plan::EventKind::Submit {
            handler.event = exact_plan::EventKind::Press;
        }
    }
    for fetch in &mut run.fetches {
        if plan
            .fetch_parts(fetch.headers)
            .any(|(_, value)| value.contains("{secret:"))
        {
            fetch.headers.len = 0;
        }
    }
    let viewport_types: Vec<_> = plan
        .resources
        .iter()
        .filter(|r| plan.str(r.source) == "exactViewport")
        .map(|r| r.ty.0 as usize)
        .collect();
    for ty in viewport_types {
        if let Some(row) = run.types.get_mut(ty) {
            row.fields.len = 0;
        }
    }
    run
}

/// The real side: what `Open` at `url` issued, from the door alone, or why it was refused,
/// counted in `opens`.
fn opened(plan: &Plan, app: &Plan, url: &str, opens: &mut usize) -> Result<Vec<Asked>, String> {
    *opens += 1;
    let mut engine = CoreEngine::new(
        launch_runtime_plan(app),
        1,
        monospace_host(DEFAULT_VIEWPORT),
    )
    .expect("the app opens hostless");
    engine.open(url).map_err(|refusal| refusal.detail)?;
    let work = engine.take_work().into_iter();
    Ok(work.map(|w| asked(plan, w)).collect())
}

/// The derived side: the plan's rows resolved at `url`, each with its row's source and grant.
fn derived(plan: &Plan, set: &LaunchSet, resolver: Resolver, url: &str) -> Vec<Asked> {
    let rows = set
        .rows
        .iter()
        .filter_map(|row| Some((row, resolver(plan, row, url)?)));
    let rows = rows.map(|(row, w)| (row.source.clone(), row.origin.clone(), asked(plan, w)));
    rows.map(|(source, origin, a)| (a.0, source, origin, a.3, a.4, a.5, a.6, a.7))
        .collect()
}

/// The query strings a route is opened with besides none: for each query name the plan
/// declares, a value, one the web's fixtures gate on, an empty one, the name repeated, percent
/// and form encoding, and the name percent-encoded; and an unrelated parameter. `Open` refuses
/// every query string where the plan declares no name, so there one stands for all.
fn queries(plan: &Plan) -> Vec<String> {
    let names: Vec<_> = plan.query_params.iter().map(|q| plan.str(q.name)).collect();
    if names.is_empty() {
        return vec!["?q=blue".into()];
    }
    let mut queries: Vec<_> = (names.iter())
        .flat_map(|q| {
            let values = ["blue", "mute", "", "a&{q}=b", "a%20b%26c", "a+b"];
            let escaped: String = q.bytes().map(|b| format!("%{b:02X}")).collect();
            let values = values.map(|v| format!("?{q}={}", v.replace("{q}", q)));
            values.into_iter().chain([format!("?{escaped}=blue")])
        })
        .collect();
    queries.push("?other=1".into());
    queries
}

/// Where a walk opens an app with each of its [`queries`]. Where the plan declares no query
/// name, the root alone takes the one.
#[derive(Clone, Copy)]
enum Queried {
    /// The root and each route's first sample.
    Everywhere,
    /// The first sample of the first route with a parameter, or the root where none has one.
    Once,
}

/// Launch URLs from the plan's routes: the root, each pattern with a sample, an empty, an
/// escaped parameter and one equal to the route's name, and a path no route declares; and
/// each of [`queries`] where `queried` places them.
fn urls(plan: &Plan, queried: Queried) -> Vec<String> {
    let mut urls = vec!["/".to_string(), "/no/such/place".into()];
    let (mut firsts, mut parameter) = (vec!["/".to_string()], None);
    for route in plan.routes.iter().filter(|r| !r.notfound) {
        let pattern = plan.str(route.pattern);
        for sample in ["7", "", "a b&é~", plan.str(route.name)] {
            let segments = pattern.split('/').map(|s| match s.starts_with(':') {
                true => exact_route::encode_uri_component(sample),
                false => s.to_string(),
            });
            let url = segments.collect::<Vec<_>>().join("/");
            if sample == "7" {
                firsts.push(url.clone());
                if pattern.contains("/:") && parameter.is_none() {
                    parameter = Some(url.clone());
                }
            }
            urls.push(url);
        }
    }
    let places = match (plan.query_params.is_empty(), queried, parameter) {
        (false, Queried::Everywhere, _) => firsts,
        (false, Queried::Once, Some(first)) => vec![first],
        _ => vec!["/".to_string()],
    };
    for place in places {
        urls.extend(queries(plan).into_iter().map(|q| format!("{place}{q}")));
    }
    let mut unique = Vec::new();
    for url in urls {
        if !unique.contains(&url) {
            unique.push(url);
        }
    }
    unique
}

/// One app, compiled once, and what `Open` did at each of its launch URLs.
struct Opened {
    name: String,
    plan: Plan,
    /// (URL, the requests `Open` issued there or why it was refused).
    at: Vec<(String, Result<Vec<Asked>, String>)>,
}

/// The real side of a set of apps, read once and compared with any derivation.
#[derive(Default)]
struct Walk {
    apps: Vec<Opened>,
    /// (app, why) of each app not opened.
    skipped: Vec<(String, &'static str)>,
    compiles: usize,
    opens: usize,
}

impl Walk {
    /// The apps named `names`, every one of which the walk opened.
    fn only(&self, names: &[&str]) -> Vec<&Opened> {
        let apps: Vec<_> = (self.apps.iter())
            .filter(|a| names.contains(&a.name.as_str()))
            .collect();
        assert_eq!(apps.len(), names.len(), "{names:?} are opened");
        apps
    }

    fn app(&self, name: &str) -> &Opened {
        self.only(&[name])[0]
    }
}

/// The contract at `source` compiled, counted in `compiles`.
fn compile(source: &Path, compiles: &mut usize) -> Option<Plan> {
    *compiles += 1;
    contract::compile_path(source).ok()
}

/// How a walk compiles an app and opens it at a URL, each counted where it is done.
struct Steps {
    compile: fn(&Path, &mut usize) -> Option<Plan>,
    open: fn(&Plan, &Plan, &str, &mut usize) -> Result<Vec<Asked>, String>,
}

const STEPS: Steps = Steps {
    compile,
    open: opened,
};

/// Compile each app once and open it at each of its [`urls`], with its query strings where
/// `queried` places them, by `steps`. An app is skipped when it does not compile, declares no
/// root source or does not open hostless.
fn walk(apps: &[(String, PathBuf)], queried: Queried, steps: &Steps) -> Walk {
    let mut walk = Walk::default();
    for (name, source) in apps {
        let Some(plan) = (steps.compile)(source, &mut walk.compiles) else {
            walk.skipped.push((name.clone(), "does not compile"));
            continue;
        };
        let root_declared = (plan.resources.iter())
            .any(|r| r.each.is_empty() && plan.fetch_named(plan.str(r.source)).is_some());
        let hostless = CoreEngine::new(
            launch_runtime_plan(&plan),
            1,
            monospace_host(DEFAULT_VIEWPORT),
        )
        .is_ok();
        let why = match (root_declared, hostless) {
            (false, _) => "no root declared source",
            (_, false) => "does not open hostless",
            _ => "",
        };
        if !why.is_empty() {
            walk.skipped.push((name.clone(), why));
            continue;
        }
        let mut at = Vec::new();
        for url in urls(&plan, queried) {
            let real = (steps.open)(&plan, &plan, &url, &mut walk.opens);
            at.push((url, real));
        }
        let name = name.clone();
        walk.apps.push(Opened { name, plan, at });
    }
    walk
}

#[derive(Default, Debug)]
struct Table {
    /// (app, URL, request) that a row derives and `Open` does not make.
    wrong: Vec<(String, String, Asked)>,
    /// (app, URL, request, why no row) that `Open` makes and no row derives.
    missed: Vec<(String, String, Asked, String)>,
    /// (app, URL, why) where `Open` was refused: the early set presumes a successful `Open`,
    /// so nothing is compared there.
    refused: Vec<(String, String, String)>,
    /// (app, URL, requests derived) where `Open` was refused for a query name the plan does
    /// not declare, or names twice.
    unqueried: Vec<(String, String, usize)>,
    /// (app, URL) where `Open` took a query name the plan does not declare, or one twice.
    taken: Vec<(String, String)>,
    /// (URL, request) of each derived request that is not a `GET`.
    not_get: Vec<(String, Asked)>,
    /// (app, URL, asked by `Open`, derived).
    lines: Vec<(String, String, usize, usize)>,
    apps: usize,
}

fn apps_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps")
}

fn probe() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/launch")
}

fn route_requests() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/tests/route-requests")
}

/// The web's four route-request fixture contracts, each `(name, contract)`.
fn web() -> Vec<(String, PathBuf)> {
    let named = [
        ("requests", "app"),
        ("route-gate", "route-gate"),
        ("ordering", "ordering"),
        ("control", "control"),
    ];
    let file = |f: &str| route_requests().join(format!("{f}.contract"));
    named.map(|(n, f)| (format!("web:{n}"), file(f))).to_vec()
}

/// The apps the default run walks: the probe and its `kinds` and `names` fixtures, `notes`,
/// `navigation-forms` and the web's route-request fixtures.
fn fixtures() -> Vec<(String, PathBuf)> {
    let mut apps: Vec<(String, PathBuf)> = vec![
        ("launch".into(), probe().join("app.contract")),
        ("kinds".into(), probe().join("kinds/app.contract")),
        ("names".into(), probe().join("names/app.contract")),
    ];
    for name in ["notes", "navigation-forms"] {
        apps.push((name.into(), apps_root().join(name).join("app.contract")));
    }
    apps.extend(web());
    apps
}

/// Every app under `apps/`, at any depth, by its directory, and the web's route-request
/// fixtures, each `(name, contract)`. The web's `ownership` is opened as its `owners8` is,
/// under an eight-row routes table.
fn every_app() -> Vec<(String, PathBuf)> {
    let mut owners = String::from("routes nav\n  list \"/\" render=build\n");
    owners.push_str("    detail \"/items/:id\" render=request\n");
    for i in 2..8 {
        owners.push_str(&format!("    filler{i} \"/filler-{i}\" render=build\n"));
    }
    let ownership = route_requests().join("ownership.contract");
    owners.push_str(&std::fs::read_to_string(ownership).unwrap());
    let owned = Path::new(env!("CARGO_TARGET_TMPDIR")).join("launch-owners8.contract");
    std::fs::write(&owned, owners).unwrap();
    let mut apps: Vec<_> = (app_dirs().into_iter())
        .map(|dir| {
            let name = dir.strip_prefix(apps_root()).unwrap_or(&dir);
            (name.to_string_lossy().to_string(), dir.join("app.contract"))
        })
        .collect();
    apps.extend(web());
    apps.push(("web:owners8".into(), owned));
    apps
}

/// Every directory under `apps/`, at any depth, that holds an `app.contract`.
fn app_dirs() -> Vec<PathBuf> {
    let (mut apps, mut dirs) = (Vec::new(), vec![apps_root()]);
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            }
        }
        if dir.join("app.contract").exists() {
            apps.push(dir);
        }
    }
    apps.sort();
    apps
}

/// Every mismatch over `apps`, both directions, before any is fixed.
fn compare<'a>(
    apps: impl IntoIterator<Item = &'a Opened>,
    resolver: Resolver,
    mutate: impl Fn(&mut LaunchSet),
) -> Table {
    let mut table = Table::default();
    for app in apps {
        let (name, plan) = (&app.name, &app.plan);
        table.apps += 1;
        let mut set = LaunchSet::derive(plan);
        mutate(&mut set);
        for (url, real) in &app.at {
            let ours = derived(plan, &set, resolver, url);
            let real = match (real, undeclared(plan, url)) {
                (Ok(_), true) => {
                    table.taken.push((name.clone(), url.clone()));
                    continue;
                }
                (Ok(real), false) => real.clone(),
                (Err(_), true) => {
                    table
                        .unqueried
                        .push((name.clone(), url.clone(), ours.len()));
                    continue;
                }
                (Err(why), false) => {
                    table.refused.push((name.clone(), url.clone(), why.clone()));
                    continue;
                }
            };
            table
                .lines
                .push((name.clone(), url.clone(), real.len(), ours.len()));
            for r in ours.iter().filter(|r| r.3 != "GET") {
                table.not_get.push((url.clone(), r.clone()));
            }
            let mut unmatched = real;
            for r in ours {
                match unmatched.iter().position(|u| *u == r) {
                    Some(i) => drop(unmatched.swap_remove(i)),
                    None => table.wrong.push((name.clone(), url.clone(), r)),
                }
            }
            for r in &unmatched {
                let why = set
                    .refused
                    .iter()
                    .find(|(n, ..)| *n == r.0)
                    .map(|(_, why, _)| *why);
                let why = why.unwrap_or(UNRESOLVED).to_string();
                table
                    .missed
                    .push((name.clone(), url.clone(), r.clone(), why));
            }
        }
    }
    table
}

/// Whether `url`'s query names a parameter `plan` does not declare, or one twice. Each name is
/// read by the spelling `Open` reads a location with, which decodes it and refuses it twice.
fn undeclared(plan: &Plan, url: &str) -> bool {
    use exact_location::{Query, Routes, Spelling};
    let declared = |n: &String| plan.query_params.iter().any(|q| plan.str(q.name) == n);
    let read = Query.read(&Routes::new(&[]).unwrap(), url);
    read.map_or(true, |wire| !wire.query.keys().all(declared))
}

/// Why a row is missed when the derivation named no reason: it derived the row and `resolve`
/// withheld it.
const UNRESOLVED: &str = "derived, but not resolved here";

/// The apps whose every request at launch the derivation admits, a query parameter or a
/// branch on the route name among them: no request `Open` makes there is missed.
const AGREED: [&str; 8] = [
    "navigation-forms",
    "web-fixture/delivery-turn/startup",
    "web-fixture/pages",
    "web-fixture/routes",
    "web-fixture/tabs",
    "web-fixture/words-beside-live",
    "web:requests",
    "web:route-gate",
];

/// The `Open` calls the default run makes: the walk of the [`fixtures`].
const OPENS: usize = 80;

/// The least a walk compares: apps with a root declared source, launch URLs whose `Open`
/// succeeds, and of those, URLs with a query.
type Floors = (usize, usize, usize);

/// The check: no wrong early request on any app, no row resolved where `Open` refuses the
/// query and no query `Open` takes that the plan does not declare, and every miss a row refused
/// by name and none on [`AGREED`], over at least `floors`. An `Open` that is refused is
/// compared with nothing, so an app may be added with any routes.
fn holds(table: &Table, floors: Floors) -> Result<(), String> {
    if !table.not_get.is_empty() {
        return Err(format!("not a GET: {:#?}", table.not_get));
    }
    if !table.wrong.is_empty() {
        return Err(format!("wrong early requests: {:#?}", table.wrong));
    }
    // A URL whose query `Open` refuses resolves no row: the resolver reads it as `Open` does.
    let sent: Vec<_> = table.unqueried.iter().filter(|u| u.2 > 0).collect();
    if !sent.is_empty() {
        return Err(format!("derived where Open refuses the query: {sent:#?}"));
    }
    if !table.taken.is_empty() {
        return Err(format!("Open took an undeclared query: {:#?}", table.taken));
    }
    let mut misses: Vec<_> = (table.missed.iter())
        .map(|(app, _, r, why)| (app.as_str(), r.0.as_str(), why.as_str()))
        .collect();
    (misses.sort(), misses.dedup());
    // A miss is a row the derivation refused by name. A row it derived and `resolve` then
    // withheld where `Open` asked is a disagreement about the gate.
    if (misses.iter()).any(|m| m.2 == UNRESOLVED || AGREED.contains(&m.0)) {
        return Err(format!("misses: {misses:#?}"));
    }
    let queried = table.lines.iter().filter(|l| l.1.contains('?')).count();
    let (apps, urls) = (table.apps, table.lines.len());
    match apps >= floors.0 && urls >= floors.1 && queried >= floors.2 {
        true => Ok(()),
        false => Err(format!(
            "only {apps} apps and {urls} URLs ({queried} with a query) compared"
        )),
    }
}

fn print(walk: &Walk, table: &Table) {
    for (app, url, real, ours) in &table.lines {
        println!("{app:<18} {url:<22} open asks {real}  derived {ours}");
    }
    for (app, url, why) in &table.refused {
        println!("{app:<18} {url:<22} open refused: {why}");
    }
    for (app, url, r, why) in &table.missed {
        println!("miss {app} {url} {} {}: {why}", r.0, r.4);
    }
    for (app, url, r) in &table.wrong {
        println!("wrong {app} {url} {} {}", r.0, r.4);
    }
    let skipped = |why| walk.skipped.iter().filter(|s| s.1 == why).count();
    let whys = [
        "does not compile",
        "no root declared source",
        "does not open hostless",
    ];
    println!(
        "{} apps, {} URLs compared; {} compiles, {} Open calls; skipped {:?}",
        table.apps,
        table.lines.len(),
        walk.compiles,
        walk.opens,
        whys.map(skipped)
    );
    for (app, why) in walk.skipped.iter().filter(|s| s.1 != whys[1]) {
        println!("skipped {app}: {why}");
    }
}

fn unchanged(_: &mut LaunchSet) {}

/// Every app under `apps/` and the web's fixtures, with the floors of the whole walk; and the
/// seed whose case is an [`AGREED`] app outside the [`fixtures`].
#[test]
#[ignore = "walks every app under apps/"]
fn launch_rows_equal_what_open_asks_on_every_app() {
    let walk = walk(&every_app(), Queried::Everywhere, &STEPS);
    let table = compare(&walk.apps, resolve, unchanged);
    print(&walk, &table);
    holds(&table, (35, 251, 120)).unwrap();
    branch_refused_again(&walk, &["web-fixture/pages", "navigation-forms"]);
}

/// Each check of the fixtures' walk, by name.
macro_rules! checks {
    ($($check:ident),* $(,)?) => {
        [$((stringify!($check), $check as fn(&Walk))),*]
    };
}

/// The fixtures, each opened once at its routes and query strings, and every check and seed
/// over that one walk; each failure is named, all in one run.
#[test]
fn launch_rows_equal_what_open_asks_on_the_fixtures() {
    let walk = walk(&fixtures(), Queried::Once, &STEPS);
    let checks = checks![
        fixtures_hold,
        seed_detail_resolved_at_the_root_is_refused,
        seed_another_id_is_refused,
        seed_a_patch_row_is_refused,
        seed_a_templated_header_row_is_refused,
        seed_a_state_gated_row_is_refused,
        refusals_are_named_and_the_admitted_row_is_asked,
        an_equality_of_two_kinds_derives_no_row,
        a_parameter_equal_to_the_route_name_is_skipped,
        seed_a_duplicated_row_is_refused,
        seed_a_row_with_another_source_is_refused,
        a_query_parameter_and_a_branch_argument_are_derived,
        seed_a_query_parameter_of_another_name_is_refused,
        seed_an_absent_parameter_read_as_undefined_is_refused,
        seed_the_other_way_of_a_branch_is_refused,
        seed_a_branch_taken_its_first_way_is_refused,
        seed_a_repeated_parameter_read_once_is_refused,
        seed_a_query_value_encoded_twice_is_refused,
        seed_a_gate_on_a_query_parameter_of_another_name_is_refused,
        seed_a_branch_argument_refused_again_is_refused,
        seed_an_undeclared_query_taken_is_refused,
        fixtures_are_opened_within_the_ceiling,
        seed_every_route_queried_or_a_compile_per_open_is_refused,
        seed_a_doubled_compile_is_refused,
    ];
    let run =
        |check: fn(&Walk)| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(&walk)));
    let failed: Vec<_> = (checks.into_iter())
        .filter(|(_, check)| run(*check).is_err())
        .map(|(name, _)| name)
        .collect();
    assert!(failed.is_empty(), "failed: {failed:#?}");
}

/// A walk's cost: one compile for each app and one `Open` for each launch URL, at most
/// [`OPENS`] in all.
fn within_the_ceiling(
    opens: usize,
    urls: usize,
    compiles: usize,
    apps: usize,
) -> Result<(), String> {
    match opens <= OPENS && opens == urls && compiles == apps {
        true => Ok(()),
        false => Err(format!(
            "{opens} Open calls for {urls} URLs and {compiles} compiles for {apps} apps"
        )),
    }
}

/// The cost of `walk` over `apps` apps, as it counted where it compiled and opened.
fn counted(walk: &Walk, apps: usize) -> Result<(), String> {
    let urls = walk.apps.iter().map(|a| a.at.len()).sum();
    within_the_ceiling(walk.opens, urls, walk.compiles, apps)
}

fn fixtures_are_opened_within_the_ceiling(walk: &Walk) {
    counted(walk, fixtures().len()).unwrap();
}

/// The seed is a walk whose compile is called twice for its one app, a contract that does not
/// compile, so it opens nothing.
fn seed_a_doubled_compile_is_refused(_: &Walk) {
    let doubled = Steps {
        compile: |source, compiles| {
            let _ = compile(source, compiles);
            compile(source, compiles)
        },
        ..STEPS
    };
    let apps = [("absent".to_string(), probe().join("absent/app.contract"))];
    let walk = walk(&apps, Queried::Once, &doubled);
    let why = counted(&walk, apps.len()).unwrap_err();
    assert_eq!(why, "0 Open calls for 0 URLs and 2 compiles for 1 apps");
}

/// The seed is a walk whose `Open` is called twice at each launch URL of `kinds`; it costs six
/// `Open` calls, so it is hourly.
#[test]
#[ignore = "opens kinds twice at each launch URL"]
fn launch_seed_a_doubled_open_is_refused() {
    let doubled = Steps {
        open: |plan, app, url, opens| {
            let _ = opened(plan, app, url, opens);
            opened(plan, app, url, opens)
        },
        ..STEPS
    };
    let apps = [("kinds".to_string(), probe().join("kinds/app.contract"))];
    let walk = walk(&apps, Queried::Once, &doubled);
    let why = counted(&walk, apps.len()).unwrap_err();
    assert_eq!(why, "6 Open calls for 3 URLs and 1 compiles for 1 apps");
}

/// The seeds, counted without opening: the fixtures opened with each query string at every
/// route, as the hourly walk opens its apps, and compiled again at each `Open`.
fn seed_every_route_queried_or_a_compile_per_open_is_refused(walk: &Walk) {
    let urls = |a: &Opened| urls(&a.plan, Queried::Everywhere).len();
    let everywhere = walk.apps.iter().map(urls).sum::<usize>();
    let apps = fixtures().len();
    let why = within_the_ceiling(everywhere, everywhere, walk.compiles, apps).unwrap_err();
    assert!(
        why.starts_with(&format!("{everywhere} Open calls")),
        "{why}"
    );
    let compiles = walk.compiles + walk.opens;
    let why = within_the_ceiling(walk.opens, walk.opens, compiles, apps).unwrap_err();
    assert!(why.contains(&format!("{compiles} compiles")), "{why}");
}

/// The fixtures hold, every one of them compared but `control`, which declares no source.
fn fixtures_hold(walk: &Walk) {
    let table = compare(&walk.apps, resolve, unchanged);
    print(walk, &table);
    let skipped: Vec<_> = walk.skipped.iter().map(|s| (s.0.as_str(), s.1)).collect();
    assert_eq!(skipped, [("web:control", "no root declared source")]);
    holds(&table, (8, 48, 10)).unwrap();
}

/// A seed fails for its own reason: a wrong early request of `resource` at `url`.
fn refuses(table: &Table, resource: &str, url: &str) {
    let why = holds(table, (0, 0, 0)).expect_err("the seed is refused");
    assert!(why.starts_with("wrong early requests"), "{why}");
    let wrong = |(_, u, r): &(String, String, Asked)| r.0 == resource && u == url;
    assert!(table.wrong.iter().any(wrong), "{:#?}", table.wrong);
}

/// The row a derivation that ignored `resource`'s gate and refusal would hold.
fn row_for(plan: &Plan, resource: &str, args: Vec<Launch>) -> LaunchRow {
    let r = plan.resources.iter().find(|r| plan.str(r.name) == resource);
    let f = plan.fetch_named(plan.str(r.unwrap().source)).unwrap();
    let names = plan.fetch_parts(f.params).map(|(n, _)| n.to_string());
    LaunchRow {
        resource: resource.into(),
        source: plan.str(plan.sources[f.source.0 as usize].name).into(),
        method: plan.str(f.method).into(),
        url: plan.str(f.url).into(),
        origin: plan.str(f.origin).into(),
        headers: vec![("Accept".into(), "application/json".into())],
        gate: Launch::Literal(Value::Bool(true)),
        args: names.zip(args).collect(),
    }
}

fn seed_detail_resolved_at_the_root_is_refused(walk: &Walk) {
    let seed = |set: &mut LaunchSet| {
        let detail = set
            .rows
            .iter_mut()
            .find(|r| r.resource == "detail")
            .unwrap();
        detail.gate = Launch::Literal(Value::Bool(true));
    };
    refuses(
        &compare(walk.only(&["notes"]), resolve, seed),
        "detail",
        "/",
    );
}

fn seed_another_id_is_refused(walk: &Walk) {
    let seed: Resolver = |plan, row, url| match url {
        "/notes/7" => resolve(plan, row, "/notes/2"),
        url => resolve(plan, row, url),
    };
    let table = compare(walk.only(&["notes"]), seed, unchanged);
    refuses(&table, "detail", "/notes/7");
}

/// The check of a seed that adds `nonGet`'s row, which a derivation that read no method
/// would hold: it is refused for its method, and each refused request is the one `Open`
/// makes there, whole, so a row wrong besides its method is not passed as a `PATCH`.
fn patch_refused(walk: &Walk, seed: impl Fn(&mut LaunchSet)) -> Result<(), String> {
    let probe = walk.app("launch");
    let table = compare([probe], resolve, seed);
    let why = holds(&table, (0, 0, 0)).expect_err("the seed is refused");
    for (url, r) in &table.not_get {
        let real = probe.at.iter().find(|(u, _)| u == url).unwrap();
        match real.1.as_ref()?.contains(r) {
            true => {}
            false => return Err(format!("{url}: Open does not ask {r:?}")),
        }
    }
    match (
        why.starts_with("not a GET"),
        table.not_get.iter().any(|(u, _)| u == "/"),
    ) {
        (true, true) => Ok(()),
        _ => Err(why),
    }
}

fn seed_a_patch_row_is_refused(walk: &Walk) {
    let plan = &walk.app("launch").plan;
    let row = |id| row_for(plan, "nonGet", vec![Launch::Literal(Value::str(id))]);
    patch_refused(walk, |set| set.rows.push(row("1"))).unwrap();
    // The seed with another argument: not the request `Open` makes.
    let why = patch_refused(walk, |set| set.rows.push(row("2"))).unwrap_err();
    assert!(why.contains("patched/2"), "{why}");
}

/// `templated` asks `read("7")`, whose header `X-Item` is `{id}`: it derives no row, by name.
/// The seed is the row a derivation without that refusal would hold, which sends the header
/// unfilled.
fn seed_a_templated_header_row_is_refused(walk: &Walk) {
    let probe = walk.app("launch");
    let id = vec![Launch::Literal(Value::str("7"))];
    let mut row = row_for(&probe.plan, "templated", id);
    row.headers.insert(0, ("X-Item".into(), "{id}".into()));
    let seed = |set: &mut LaunchSet| set.rows.push(row.clone());
    refuses(&compare([probe], resolve, seed), "templated", "/");
    let sent = ("X-Item".to_string(), "7".to_string());
    let real = probe.at.iter().find(|(u, _)| u == "/").unwrap();
    assert!((real.1.as_ref().unwrap().iter()).any(|r| r.0 == "templated" && r.5.contains(&sent)));
}

fn seed_a_state_gated_row_is_refused(walk: &Walk) {
    let row = row_for(&walk.app("launch").plan, "stateGate", vec![]);
    let seed = |set: &mut LaunchSet| set.rows = vec![row.clone()];
    refuses(
        &compare(walk.only(&["launch"]), resolve, seed),
        "stateGate",
        "/",
    );
}

/// Each shape outside the two admitted derives no row and says why, from the compiler's own
/// plan; the two it admits equal what `Open` asks.
fn refusals_are_named_and_the_admitted_row_is_asked(walk: &Walk) {
    let probe = walk.app("launch");
    let set = LaunchSet::<String>::derive(&probe.plan);
    // `deep` doubles its term at each of its 20 applications of `twice` (8,388,598 nodes
    // unbounded). It is refused once its row passes 256 nodes, and the step that passes
    // copies at most one term already counted, so it builds under 513; the rest, a few.
    assert!(set.visits[2] < 600, "{:?}", set.visits);
    let rows: Vec<_> = set.rows.iter().map(|r| r.resource.as_str()).collect();
    assert_eq!(rows, ["ok", "branched"]);
    let refused: Vec<_> = set
        .refused
        .iter()
        .map(|(n, why, _)| (n.as_str(), *why))
        .collect();
    assert_eq!(
        refused,
        [
            ("nonGet", "not a GET"),
            ("withBody", "not a GET"),
            ("secret", "names a secret"),
            ("templated", "a templated header"),
            ("stateGate", "reads state"),
            ("reply", "reads a reply"),
            ("clock", "reads the clock"),
            ("rows", "not a root resource"),
            ("platform", "not a declared source"),
            ("first", "another resource asks its source"),
            ("second", "another resource asks its source"),
            ("token", "reads a Forma token"),
            ("computed", "computed"),
            ("bad", "computed"),
            ("tested", "an argument the launch URL does not name"),
            ("deep", "too large a term"),
        ]
    );
    let table = compare([probe], resolve, unchanged);
    assert!(table.wrong.is_empty(), "{:#?}", table.wrong);
    // `Open` at `/items/item` is refused, and nothing is compared there.
    let refused: Vec<_> = table
        .refused
        .iter()
        .map(|(_, u, w)| (u.as_str(), w))
        .collect();
    assert!(matches!(refused[..], [("/items/item", _)]));
    assert!(refused
        .iter()
        .all(|(_, why)| why.contains("non-finite") || why.contains("NonFinite")));
    let asked = |r: &(String, String, Asked, String)| ["ok", "branched"].contains(&&*r.2 .0);
    assert!(!table.missed.iter().any(asked));
    // `branched` is derived at each item URL `Open` takes, and `ok` everywhere.
    let item = |url: &str| url.starts_with("/items/") && url != "/items/";
    let rows = |(_, url, real, ours): &(String, String, usize, usize)| {
        *ours == 1 + usize::from(item(url)) && real > ours
    };
    assert!(table.lines.iter().all(rows), "{:#?}", table.lines);
    assert_eq!(table.lines.iter().filter(|l| item(&l.1)).count(), 8);
}

/// The compiler writes `seven() != parseId("7")` as a number against a string, which the
/// machine traps on, refusing `Open`; the reader derives no row for it.
fn an_equality_of_two_kinds_derives_no_row(walk: &Walk) {
    let kinds = walk.app("kinds");
    let set = LaunchSet::<String>::derive(&kinds.plan);
    let refused = [(
        "kinds".to_string(),
        "compares values of different kinds",
        None,
    )];
    assert_eq!((set.rows, set.refused), (vec![], refused.to_vec()));
    let at = kinds.at.iter().find(|(u, _)| u == "/").unwrap();
    let why = at.1.as_ref().unwrap_err();
    assert!(
        why.contains("TypeMismatch")
            && (why.contains("\"kinds\" gate") || why.contains("site: Gate")),
        "{why}"
    );
}

/// A plan whose one root `GET` is gated on `a op b`; `"param"` reads the top entry's path
/// parameter and `"route"` its name, both strings.
fn compared(a: &Value, b: &Value, op: exact_plan::Opcode) -> Plan {
    use exact_plan::{asm::Asm, builder::PlanBuilder, Stdlib, TypeKind};
    let mut builder = PlanBuilder::new(0, 1);
    let string = builder.primitive(TypeKind::String);
    let unit = builder.constant(&Value::Unit);
    let router = builder.record("Router", &[("tab", string)]);
    let nav = builder.slot("nav", router, unit);
    builder.set_router(nav);
    let home = builder.route("home", "/", None, false, false);
    builder.route("item", "/items/:id", Some(home), false, false);
    builder.route("notfound", "", None, false, true);
    let seven = builder.str("7");
    let mut code = Asm::new();
    for v in [a, b] {
        match (v, v.as_str()) {
            (Value::Bool(b), _) => code.bool(*b),
            (Value::Number(n), _) => code.number(*n),
            (_, Some("param")) => code.load_slot(nav).call(Stdlib::Top).field(4).field(0),
            (_, Some("route")) => code.load_slot(nav).call(Stdlib::Top).field(1),
            _ => code.str(seven),
        };
    }
    code.simple(op);
    let gate = builder.code(code);
    let source = builder.source("s", &[], string);
    let origin = "https://x.example";
    builder.fetch(source, "GET", origin, origin, &[], &[], "", "", "");
    let r = builder.resource("r", "s", &[], string, None);
    builder.set_resource_gate(r, gate);
    builder.finish().unwrap()
}

/// The check of the matrix: a gate `a == b` or `a != b` over each pair of operands the reader
/// admits derives no row, by name, exactly when the machine traps comparing the two; and the
/// row it derives resolves at each item exactly when the machine's comparison of the two
/// there gives the gate true. `mutate` stands in for the derivation's gate.
fn matrix(mutate: fn(&mut LaunchRow)) -> Result<(), String> {
    use exact_engine_api::host_seams::compare::equal;
    let forms = [
        Value::Bool(true),
        Value::Number(7.0),
        Value::str("7"),
        Value::str("param"),
        Value::str("route"),
    ];
    let mut compared_rows = 0;
    for (a, b) in forms.iter().flat_map(|a| forms.iter().map(move |b| (a, b))) {
        for op in [exact_plan::Opcode::Eq, exact_plan::Opcode::Ne] {
            let plan = compared(a, b, op);
            let mut set = LaunchSet::<String>::derive(&plan);
            let traps = equal(a, b).is_none();
            let why: Vec<_> = set.refused.iter().map(|(_, why, _)| *why).collect();
            let refused = why == ["compares values of different kinds"];
            let row = !set.rows.is_empty();
            if (refused, row) != (traps, row && !traps) {
                return Err(format!("{a:?} {op:?} {b:?}: {why:?}"));
            }
            for row in &mut set.rows {
                mutate(row);
                compared_rows += 1;
                for id in ["7", "item", "x"] {
                    let at = |v: &Value| match v.as_str() {
                        Some("param") => Value::str(id),
                        Some("route") => Value::str("item"),
                        _ => v.clone(),
                    };
                    let holds =
                        equal(&at(a), &at(b)).map(|eq| eq == (op == exact_plan::Opcode::Eq));
                    let url = format!("/items/{id}");
                    if Some(resolve(&plan, row, &url).is_some()) != holds {
                        return Err(format!("{a:?} {op:?} {b:?} at {url}: {holds:?}"));
                    }
                }
            }
        }
    }
    // 11 pairs of one kind, both ways, less the 3 that fold to false.
    match compared_rows {
        19.. => Ok(()),
        n => Err(format!("only {n} rows compared")),
    }
}

#[test]
fn launch_equality_admits_the_pairs_the_machine_compares() {
    matrix(|_| {}).unwrap();
    // The seed: `param != route` folded to true.
    let why = matrix(|row| {
        let ne = |a, b| Launch::Not(Box::new(Launch::Eq(Box::new(a), Box::new(b))));
        if row.gate == ne(Launch::Param(0), Launch::RouteName) {
            row.gate = Launch::Literal(Value::Bool(true));
        }
    })
    .unwrap_err();
    assert!(why.ends_with("at /items/item: Some(false)"), "{why}");
}

/// `same` asks unless the item's id is its route's name: at `/items/item` `Open` skips it, and
/// so does its row. The seed is the row with that comparison folded to true.
fn a_parameter_equal_to_the_route_name_is_skipped(walk: &Walk) {
    let table = compare(walk.only(&["names"]), resolve, unchanged);
    assert!(
        table.wrong.is_empty() && table.missed.is_empty(),
        "{table:#?}"
    );
    let line = |url: &str| table.lines.iter().find(|l| l.1 == url).map(|l| (l.2, l.3));
    assert_eq!(
        (line("/items/item"), line("/items/7")),
        (Some((0, 0)), Some((1, 1)))
    );
    let seed = |set: &mut LaunchSet| set.rows[0].gate = Launch::Literal(Value::Bool(true));
    let table = compare(walk.only(&["names"]), resolve, seed);
    refuses(&table, "same", "/items/item");
}

fn seed_a_duplicated_row_is_refused(walk: &Walk) {
    let seed = |set: &mut LaunchSet| {
        let list = set.rows.iter().find(|r| r.resource == "list").unwrap();
        set.rows.push(list.clone());
    };
    refuses(&compare(walk.only(&["notes"]), resolve, seed), "list", "/");
}

fn seed_a_row_with_another_source_is_refused(walk: &Walk) {
    let seed = |set: &mut LaunchSet| {
        let detail = set.rows.iter_mut().find(|r| r.resource == "detail");
        detail.unwrap().source = "allNotes".into();
    };
    let table = compare(walk.only(&["notes"]), resolve, seed);
    refuses(&table, "detail", "/notes/7");
}

/// The web's `requests` fixture: `first` asks `item(detail ? id : "")` and `second` asks
/// `extra(id, searchParam(route, "q"))`, both when the route is `detail`.
const REQUESTS: [&str; 1] = ["web:requests"];

/// The arguments the web's `requests` fixture reads: a branch on the route name and a query
/// parameter, each derived and equal to what `Open` asks.
fn a_query_parameter_and_a_branch_argument_are_derived(walk: &Walk) {
    let table = compare(walk.only(&REQUESTS), resolve, unchanged);
    assert!(
        table.wrong.is_empty() && table.missed.is_empty(),
        "{table:#?}"
    );
    let line = |url: &str| table.lines.iter().find(|l| l.1 == url).map(|l| (l.2, l.3));
    assert_eq!(line("/items/7?q=a%20b%26c"), Some((2, 2)));
    let set = LaunchSet::<String>::derive(&walk.app(REQUESTS[0]).plan);
    let second = set.rows.iter().find(|r| r.resource == "second").unwrap();
    assert_eq!(second.args[1], ("query".into(), Launch::Query("q".into())));
}

fn seed_a_query_parameter_of_another_name_is_refused(walk: &Walk) {
    let seed = |set: &mut LaunchSet| {
        let second = set.rows.iter_mut().find(|r| r.resource == "second");
        second.unwrap().args[1].1 = Launch::Query("other".into());
    };
    let table = compare(walk.only(&REQUESTS), resolve, seed);
    refuses(&table, "second", "/items/7?q=blue");
}

fn seed_an_absent_parameter_read_as_undefined_is_refused(walk: &Walk) {
    let seed: Resolver = |plan, row, url| match url.contains("q=") {
        true => resolve(plan, row, url),
        false => resolve(plan, row, &format!("{url}?q=undefined")),
    };
    let table = compare(walk.only(&REQUESTS), seed, unchanged);
    refuses(&table, "second", "/items/7");
    assert!(table.wrong.iter().any(|w| w.2 .4.ends_with("?q=undefined")));
}

fn seed_the_other_way_of_a_branch_is_refused(walk: &Walk) {
    let seed = |set: &mut LaunchSet| {
        let first = set.rows.iter_mut().find(|r| r.resource == "first").unwrap();
        if let Launch::If(_, a, b) = &mut first.args[0].1 {
            std::mem::swap(a, b);
        }
    };
    let table = compare(walk.only(&REQUESTS), resolve, seed);
    refuses(&table, "first", "/items/7");
}

/// The seed is a `resolve` that takes each branch's first way whatever its condition: the
/// probe's `branched` is asked on the item route with `q` deciding its argument, so at `?q=mute`
/// it sends `B` where `Open` asks `M`.
fn seed_a_branch_taken_its_first_way_is_refused(walk: &Walk) {
    let seed: Resolver = |plan, row, url| {
        fn first(t: &Launch) -> Launch {
            let f = |t: &Launch| Box::new(first(t));
            match t {
                Launch::If(_, a, _) => first(a),
                Launch::Eq(a, b) => Launch::Eq(f(a), f(b)),
                Launch::Not(a) => Launch::Not(f(a)),
                t => t.clone(),
            }
        }
        let mut row = row.clone();
        row.gate = first(&row.gate);
        row.args.iter_mut().for_each(|a| a.1 = first(&a.1));
        resolve(plan, &row, url)
    };
    refuses(
        &compare(&walk.apps, seed, unchanged),
        "branched",
        "/items/7?q=mute",
    );
}

/// `Open` refuses a query that names `q` twice; a resolver that took either value would send
/// where `Open` asks nothing.
fn seed_a_repeated_parameter_read_once_is_refused(walk: &Walk) {
    let seeds: [Resolver; 2] = [
        |plan, row, url| resolve(plan, row, &url.replace("q=a&q=b", "q=b")),
        |plan, row, url| resolve(plan, row, &url.replace("q=a&q=b", "q=a")),
    ];
    for seed in seeds {
        let table = compare(walk.only(&REQUESTS), seed, unchanged);
        let why = holds(&table, (0, 0, 0)).expect_err("the seed is refused");
        assert!(
            why.starts_with("derived where Open refuses the query"),
            "{why}"
        );
        assert!(why.contains("/items/7?q=a&q=b"), "{why}");
    }
}

fn seed_a_query_value_encoded_twice_is_refused(walk: &Walk) {
    let seed: Resolver = |plan, row, url| {
        let mut request = resolve(plan, row, url)?;
        request.url = request.url.replace('%', "%25");
        Some(request)
    };
    let table = compare(walk.only(&REQUESTS), seed, unchanged);
    refuses(&table, "second", "/items/7?q=a%20b%26c");
}

/// `route-gate` asks `answer` when the route is `detail` and `q` is not `mute`; the seed
/// reads the gate's parameter by another name.
fn seed_a_gate_on_a_query_parameter_of_another_name_is_refused(walk: &Walk) {
    let seed = |set: &mut LaunchSet| {
        fn rename(t: &mut Launch) {
            match t {
                Launch::Query(q) => *q = "other".into(),
                Launch::Eq(a, b) => [a, b].into_iter().for_each(|t| rename(t)),
                Launch::Not(a) => rename(a),
                Launch::If(c, a, b) => [c, a, b].into_iter().for_each(|t| rename(t)),
                _ => {}
            }
        }
        rename(&mut set.rows[0].gate);
    };
    let table = compare(walk.only(&["web:route-gate"]), resolve, seed);
    refuses(&table, "answer", "/items/7?q=mute");
}

/// The seed is the derivation before this reader: a row whose argument is a branch is refused
/// as an argument the launch URL does not name. Its misses fall on the [`AGREED`] apps `named`.
fn branch_refused_again(walk: &Walk, named: &[&str]) {
    let seed = |set: &mut LaunchSet| {
        let branch = |r: &LaunchRow| r.args.iter().any(|a| matches!(a.1, Launch::If(..)));
        let (refused, kept) = set.rows.drain(..).partition(branch);
        set.rows = kept;
        let why = "an argument the launch URL does not name";
        let refused: Vec<LaunchRow> = refused;
        set.refused
            .extend(refused.into_iter().map(|r| (r.resource, why, None)));
    };
    let agreed = walk.apps.iter().filter(|a| AGREED.contains(&&*a.name));
    let table = compare(agreed, resolve, seed);
    let why = holds(&table, (0, 0, 0)).expect_err("the seed is refused");
    assert!(why.starts_with("misses"), "{why}");
    for app in named {
        assert!(why.contains(&format!("\"{app}\"")), "{app}: {why}");
    }
}

fn seed_a_branch_argument_refused_again_is_refused(walk: &Walk) {
    branch_refused_again(walk, &["navigation-forms", "web:requests"]);
}

/// The seed is an `Open` that took a query name the plan does not declare: `notes` at
/// `/?q=blue`, read as the requests it makes at `/`.
fn seed_an_undeclared_query_taken_is_refused(walk: &Walk) {
    let notes = walk.app("notes");
    let at_root = notes.at.iter().find(|(u, _)| u == "/").unwrap().1.clone();
    let at = (notes.at.iter())
        .map(|(url, real)| match url.as_str() {
            "/?q=blue" => (url.clone(), at_root.clone()),
            _ => (url.clone(), real.clone()),
        })
        .collect();
    let (name, plan) = (notes.name.clone(), notes.plan.clone());
    let seeded = Opened { name, plan, at };
    let why = holds(&compare([&seeded], resolve, unchanged), (0, 0, 0)).unwrap_err();
    assert!(why.starts_with("Open took an undeclared query"), "{why}");
    assert!(why.contains("/?q=blue"), "{why}");
}
