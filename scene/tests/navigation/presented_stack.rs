#![cfg(exact_native)]
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::*;
use exact_plan::Plan;
use exact_scene::{Chrome, Entry, Snapshot, Table};
use serde_json::Value;
use std::time::Instant;

const TABBED: &str = include_str!("../../../apple/tool/tests/navigation/tabbed.contract");
const URLS: [&str; 3] = ["/", "/second", "/detail"];

struct Measure;
impl StyledPlatform for Measure {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs[0].style.font_size;
        Metrics { width: (text.len() as f32 * size).min(width), height: size, baseline: size }
    }
}

fn engine(plan: &Plan) -> CoreEngine {
    let column = exact_kernel::style::metrics::column();
    let mut links = exact_core_link::dynamic(column);
    links.property_mask = (links.property_mask & !exact_core_plan::TABS)
        | exact_core_plan::tabs(plan)
        | exact_core_plan::IMAGES;
    CoreEngine::selected(
        plan.clone(),
        1,
        HostInputs {
            viewport: Viewport { width: 390., height: 844., font: 17. },
            platform: Box::new(Measure),
            column,
        },
        links,
    )
    .unwrap()
}

fn expected(e: &CoreEngine, plan: &Plan) -> (u32, Vec<u64>, Vec<u64>) {
    let value = e
        .turns(0)
        .into_iter()
        .rev()
        .flat_map(|turn| turn.writes)
        .find(|w| w.slot == "nav")
        .expect("the accepted turn records the nav value");
    let nav: Value = serde_json::from_str(&value.value).unwrap();
    let selected = nav[0].as_str().unwrap();
    let id =
        plan.routes.iter().position(|r| r.tab && plan.str(r.name) == selected).unwrap() as u32 + 1;
    let (mut presented, mut retained) = (vec![], vec![]);
    for tab in nav[1].as_array().unwrap() {
        let visits = tab[1].as_array().unwrap().iter().map(|entry| entry[0].as_u64().unwrap());
        if tab[0] == selected {
            presented.extend(visits);
        } else {
            retained.extend(visits);
        }
    }
    (id, presented, retained)
}

fn check(scene: &Snapshot, expected: (u32, Vec<u64>, Vec<u64>)) -> Result<(), String> {
    let (stack, presented, retained) = expected;
    let entries = scene.entries();
    let (active, inactive): (Vec<&Entry>, Vec<&Entry>) =
        entries.iter().map(|row| &row.0).partition(|entry| entry.stack().is_some());
    let got: Vec<_> = active.iter().map(|e| e.visit).collect();
    if active.iter().any(|e| e.stack() != Some(stack)) || got != presented {
        return Err(format!(
            "presented stack {stack} must carry {presented:?} in order, got {got:?}"
        ));
    }
    let top = active.last().unwrap();
    if top.node == 0 || top.outlet == 0 {
        return Err(format!("presented top {} has no content or outlet", top.visit));
    }
    let mut got: Vec<_> = inactive.iter().map(|e| e.visit).collect();
    let mut retained = retained;
    got.sort_unstable();
    retained.sort_unstable();
    if got != retained {
        return Err(format!("retained visits must be {retained:?}, got {got:?}"));
    }
    Ok(())
}

fn take(engine: &mut CoreEngine) -> (Revision, Acknowledgement) {
    let r = engine.take_revision().unwrap().expect("accepted navigation publishes a revision");
    let ack = Acknowledgement::new(r.header.session, r.header.revision, r.header.generation);
    (r, ack)
}

fn check_pending_input(snapshot: &Snapshot, root_control: u32) -> Result<(), &'static str> {
    if snapshot.takes_input(root_control) || !snapshot.inert(root_control) {
        return Err("a pending top leaves its previous root available to input or accessibility");
    }
    Ok(())
}

#[test]
fn a_pending_selected_visit_covers_the_previous_root_until_content_arrives() {
    let plan = contract::compile(include_str!("pending_visit.contract")).unwrap();
    let mut findings = Vec::new();
    let name = "core";
    {
        let mut e = engine(&plan);
        e.open("/").unwrap();
        let (r, ack) = take(&mut e);
        let mut held = Snapshot::default();
        held.apply(&r).unwrap();
        assert_eq!(e.acknowledge(ack), Verdict::Accepted);
        let Answered::Node(Some(button)) =
            e.sync(Question::Find { test_id: "show-detail".into() }).unwrap()
        else {
            panic!("root control is absent")
        };
        assert!(held.takes_input(button));
        assert_eq!(e.post(Event::Press { node: button }), Verdict::Queued);
        assert_eq!(e.run(), Verdict::Accepted);
        assert_eq!(e.url(), "/detail");
        let (r, ack) = take(&mut e);
        let mut seed = held.clone();
        held.apply(&r).unwrap();
        let pending = held.entries().into_iter().find(|(_, url)| url == "/detail").unwrap().0;
        assert_eq!(pending.node, 0, "{name}: detail must be waiting for data");
        assert!(pending.stack().is_some(), "{name}: pending detail must be selected");
        if let Err(why) = check_pending_input(&held, button) {
            findings.push(format!("{name}: {why}"));
        }
        let mut unselected = r;
        unselected.entries.iter_mut().find(|e| e.visit == pending.visit).unwrap().presented_stack =
            0;
        seed.apply(&unselected).unwrap();
        let why =
            check_pending_input(&seed, button).expect_err("seed dropped selection of pending top");
        eprintln!("{name}: unselected pending top refused: {why}");
        assert_eq!(e.acknowledge(ack), Verdict::Accepted);
        let [work] = e.take_work().try_into().ok().expect("one request for detail data");
        assert_eq!(
            e.deliver(
                &work.capability,
                Reply::Response {
                    status: 200,
                    headers: vec![],
                    body: br#"[{"title":"Detail"}]"#.to_vec(),
                }
            ),
            Verdict::Accepted
        );
        let (r, ack) = take(&mut e);
        held.apply(&r).unwrap();
        check(&held, expected(&e, &plan)).unwrap();
        assert_eq!(e.acknowledge(ack), Verdict::Accepted);
        assert!(!held.takes_input(button));
        e.open("/").unwrap();
        let (r, _) = take(&mut e);
        held.apply(&r).unwrap();
        assert!(held.takes_input(button));
    }
    assert!(findings.is_empty(), "{}", findings.join("\n"));
}

fn check_bar(scene: &Snapshot, url: &str, bar: exact_kernel::bars::Bar) -> Result<(), String> {
    let entry = scene
        .entries()
        .into_iter()
        .find(|(entry, path)| path == url && entry.stack().is_some())
        .ok_or_else(|| format!("selected visit for {url} is absent"))?
        .0;
    let (row, _) =
        scene.row::<Chrome>(entry.node).ok_or_else(|| format!("{url} has no chrome row"))?;
    if row.bar != bar as u32 {
        return Err(format!("{url} carries bar {}, expected {}", row.bar, bar as u32));
    }
    Ok(())
}

#[test]
fn each_tab_root_has_root_chrome_in_both_publications() {
    use exact_kernel::bars::Bar::{Back, Hidden};
    let plan = contract::compile(include_str!("auto_tab_roots.contract")).unwrap();
    let mut findings = Vec::new();
    let name = "core";
    {
        for cold in ["/", "/second"] {
            let mut e = engine(&plan);
            let mut held = Snapshot::default();
            let other = if cold == "/" { "/second" } else { "/" };
            for (url, bar) in [(cold, Hidden), (other, Hidden), ("/detail", Back)] {
                e.open(url).unwrap();
                let (r, ack) = take(&mut e);
                let mut seed = held.clone();
                held.apply(&r).unwrap();
                assert_eq!(e.acknowledge(ack), Verdict::Accepted);
                if let Err(why) = check_bar(&held, url, bar) {
                    findings.push(format!("{name} cold {cold}: {why}"));
                }
                if url == "/second" && cold == url {
                    let node =
                        held.entries().into_iter().find(|(_, path)| path == url).unwrap().0.node;
                    let mut wrong = r;
                    wrong.chrome.iter_mut().find(|row| row.node == node).unwrap().bar = Back as u32;
                    seed.apply(&wrong).unwrap();
                    let why = check_bar(&seed, url, Hidden).expect_err("global visit order seed");
                    assert_eq!(why, "/second carries bar 1, expected 2");
                    eprintln!("{name}: {why}");
                }
            }
        }
    }
    assert!(findings.is_empty(), "{}", findings.join("\n"));
}

fn check_tab_assignment(
    e: &mut CoreEngine,
    plan: &Plan,
    verdict: Verdict,
    development: bool,
) -> Result<(), String> {
    let turn = e.turns(0).pop().unwrap();
    if verdict != Verdict::CommitRefused {
        return Err(format!("undeclared tab assignment was {verdict:?} at {}", e.url()));
    }
    if development {
        let refusal = e.action_refusal(turn.index).map(|r| r.message(plan));
        assert!(
            refusal.as_deref().is_some_and(|why| why.contains("router") && why.contains("refused")),
            "{refusal:?}"
        );
    }
    assert!(turn.writes.is_empty());
    assert_eq!(e.url(), "/");
    assert!(e.take_revision().unwrap().is_none());
    Ok(())
}

#[test]
fn an_assigned_router_cannot_name_an_undeclared_stack() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/navigation/assigned_tab.contract");
    let (plan, map) = contract::compile_path_mapped(&path).unwrap();
    let bytes = plan.encode();
    let sites = map.development_table(&bytes, path.parent().unwrap()).unwrap();
    let mut failures = Vec::new();
    let name = "core";
    for (development, seeded) in [(true, false), (false, false), (true, true)] {
        let mut e = engine(&plan);
        if development {
            e.development_sites(&sites).unwrap();
        }
        e.open("/").unwrap();
        let (_, ack) = take(&mut e);
        assert_eq!(e.acknowledge(ack), Verdict::Accepted);
        let work = e.take_work();
        let [work] = work.as_slice() else { panic!("one router value request: {work:?}") };
        let body = br#"{"tab":"detail","tabs":[{"name":"detail","stack":[{"id":8,"name":"detail","url":"/detail","tab":"detail","params":{},"fragment":""}]}],"next":9}"#;
        assert_eq!(
            e.deliver(
                &work.capability,
                Reply::Response { status: 200, headers: vec![], body: body.to_vec() }
            ),
            Verdict::Accepted
        );
        let (_, ack) = take(&mut e);
        assert_eq!(e.acknowledge(ack), Verdict::Accepted);
        let find = |engine: &mut CoreEngine, id: &str| {
            let Answered::Node(Some(node)) =
                engine.sync(Question::Find { test_id: id.into() }).unwrap()
            else {
                panic!("missing {id}")
            };
            node
        };
        let candidate = find(&mut e, "candidate");
        assert_eq!(
            e.sync(Question::Text { node: candidate }),
            Ok(Answered::Texts(vec!["detail".into()]))
        );
        let button = find(&mut e, "adopt");
        assert_eq!(e.post(Event::Press { node: button }), Verdict::Queued);
        let verdict = e.run();
        if seeded {
            let why = check_tab_assignment(&mut e, &plan, Verdict::Accepted, false)
                .expect_err("unchecked router seed");
            assert!(why.starts_with("undeclared tab assignment was Accepted"), "{why}");
            eprintln!("{name}: unchecked router refused: {why}");
        } else if let Err(why) = check_tab_assignment(&mut e, &plan, verdict, development) {
            failures.push(format!("{name} development={development}: {why}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn cold_and_live_tab_urls_publish_the_router_stack() {
    let plan = contract::compile(TABBED).unwrap();
    let mut failures = vec![];
    let name = "core";
    for cold in URLS {
        for destination in URLS.into_iter().filter(|url| *url != cold) {
            let mut e = engine(&plan);
            let mut held = Snapshot::default();
            for (url, step) in [(cold, "cold"), (destination, "live")] {
                assert_eq!(e.open(url).unwrap(), url);
                let (revision, ack) = take(&mut e);
                held.apply(&revision).unwrap();
                if let Err(why) = check(&held, expected(&e, &plan)) {
                    failures.push(format!("{name} {cold} -> {destination} {step} {url}: {why}"));
                }
                assert_eq!(e.acknowledge(ack), Verdict::Accepted);
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn the_same_check_refuses_a_dropped_publication_and_an_inactive_binding() {
    let plan = contract::compile(TABBED).unwrap();
    let mut e = engine(&plan);
    e.open("/second").unwrap();
    let (r, _) = take(&mut e);
    let wanted = expected(&e, &plan);
    let mut dropped = r.clone();
    for entry in &mut dropped.entries {
        entry.presented_stack = 0;
    }
    let mut wrong = r;
    let retained = wrong.entries.iter_mut().find(|e| wanted.2.contains(&e.visit)).unwrap();
    retained.presented_stack = wanted.0;
    for (seed, revision) in [("dropped publication", dropped), ("inactive binding", wrong)] {
        let mut held = Snapshot::default();
        held.apply(&revision).unwrap();
        let why = check(&held, wanted.clone()).expect_err(seed);
        assert!(why.starts_with("presented stack "), "{seed}: {why}");
        eprintln!("{seed} refused: {why}");
    }
}

#[test]
fn a_refused_url_and_aborted_apply_leave_the_previous_scene_held() {
    let plan = contract::compile(TABBED).unwrap();
    {
        let mut e = engine(&plan);
        e.open("/").unwrap();
        let (first, ack) = take(&mut e);
        let mut held = Snapshot::default();
        held.apply(&first).unwrap();
        assert_eq!(e.acknowledge(ack), Verdict::Accepted);
        let before = held.tables();
        assert!(e.open("/?unadmitted=1").is_err());
        assert_eq!(e.url(), "/");
        assert!(e.take_revision().unwrap().is_none());
        assert_eq!(held.tables(), before);
        e.open("/second").unwrap();
        let (mut next, ack) = take(&mut e);
        next.header.base += 1;
        assert!(held.apply(&next).unwrap_err().contains("does not follow"));
        assert_eq!(e.refuse(ack), Verdict::Accepted);
        assert_eq!(held.tables(), before);
        let (retry, ack) = take(&mut e);
        assert_eq!(retry.header.whole, 1);
        held.apply(&retry).unwrap();
        check(&held, expected(&e, &plan)).unwrap();
        assert_eq!(e.acknowledge(ack), Verdict::Accepted);
    }
}

fn generated(tabs: usize, depth: usize) -> String {
    let mut source = String::from("routes nav\n");
    for tab in 0..tabs {
        let name =
            ["first", "second"].get(tab).map_or_else(|| format!("t{tab}"), |n| n.to_string());
        let url = if tab == 0 { "/".into() } else { format!("/t{tab}") };
        source += &format!("  tab {name} \"{url}\"\n");
        for entry in 1..depth {
            source += &format!("{}d{tab}_{entry} \"/t{tab}/d{entry}\"\n", "  ".repeat(entry + 1));
        }
    }
    source += "component App\n";
    source += TABBED.split_once("component App\n").unwrap().1;
    source
}

fn entry_work(r: &Revision) -> usize {
    r.entries.len() + r.removals.iter().filter(|r| r.table == Table::Entry as u32).count()
}

#[test]
fn a_tab_change_publishes_only_departing_and_entering_entries() {
    let name = "core";
    {
        for (tabs, depth) in [(2, 1), (8, 1), (8, 8)] {
            let plan = contract::compile(&generated(tabs, depth)).unwrap();
            let mut e = engine(&plan);
            let mut held = Snapshot::default();
            let mut open = |e: &mut CoreEngine, url: &str| {
                assert_eq!(e.open(url).unwrap(), url);
                let (r, ack) = take(e);
                held.apply(&r).unwrap();
                assert_eq!(e.acknowledge(ack), Verdict::Accepted);
            };
            open(&mut e, "/");
            for tab in 0..tabs {
                if tab != 0 {
                    open(&mut e, &format!("/t{tab}"));
                }
                for entry in 1..depth {
                    open(&mut e, &format!("/t{tab}/d{entry}"));
                }
                let (_, selected, retained) = expected(&e, &plan);
                assert_eq!(selected.len(), depth, "warm depth on tab {tab}");
                assert_eq!(retained.len(), tab * depth + tabs - tab - 1, "warm visits");
            }
            let start = Instant::now();
            let Answered::Node(Some(button)) =
                e.sync(Question::Find { test_id: "tab-first".into() }).unwrap()
            else {
                panic!("missing first tab")
            };
            assert_eq!(e.post(Event::Press { node: button }), Verdict::Queued);
            assert_eq!(e.run(), Verdict::Accepted);
            let (mut r, ack) = take(&mut e);
            let count = entry_work(&r);
            eprintln!("{name} T={tabs} S={depth}: entries={count}, {:?}", start.elapsed());
            assert_eq!(count, 2 * depth, "{name} T={tabs} S={depth}");
            held.apply(&r).unwrap();
            check(&held, expected(&e, &plan)).unwrap();
            assert_eq!(e.acknowledge(ack), Verdict::Accepted);
            let url = e.url();
            assert_eq!(e.open(&url).unwrap(), url);
            assert_eq!(e.take_revision().unwrap().as_ref().map_or(0, entry_work), 0);
            if tabs > 2 {
                r.entries = held.entries().into_iter().map(|(entry, _)| *entry).collect();
                let excess = entry_work(&r);
                assert!(excess > 2 * depth, "{name}: all-tabs seed escaped");
                eprintln!("{name}: all-tabs publication refused at {excess} > {}", 2 * depth);
            }
        }
    }
}

fn no_republication(revision: Option<&Revision>) -> Result<(), String> {
    match revision {
        Some(r) => Err(format!("opening the current URL published revision {}", r.header.revision)),
        None => Ok(()),
    }
}

#[test]
fn an_untabbed_native_app_keeps_root_and_back_chrome() {
    let plan = contract::compile(
        r#"routes nav
  home "/"
    detail "/detail"
component App
  view
    main navigationKey=`${top(nav).id}` navigationBack="back"
      for e in stack(nav) key=e.id
        column navigationKey=`${e.id}` navigationBar="auto"
          text e.name
"#,
    )
    .unwrap();
    {
        let mut e = engine(&plan);
        let mut held = Snapshot::default();
        for (url, bar) in
            [("/", exact_kernel::bars::Bar::Hidden), ("/detail", exact_kernel::bars::Bar::Back)]
        {
            e.open(url).unwrap();
            let (r, ack) = take(&mut e);
            held.apply(&r).unwrap();
            assert_eq!(e.acknowledge(ack), Verdict::Accepted);
            let entries = held.entries();
            assert!(entries.iter().all(|(entry, _)| entry.stack().is_none()));
            let (top, path) = entries.last().unwrap();
            assert_eq!(path, url);
            assert_eq!(held.row::<Chrome>(top.node).unwrap().0.bar, bar as u32);
            assert_eq!(held.header.schema, exact_scene::SCHEMA);
            eprintln!("untabbed native schema {}, {url}, bar {bar:?}", held.header.schema);
        }
    }
}

#[test]
fn first_second_and_opening_the_current_url_publish_no_extra_revision() {
    let plan = contract::compile(TABBED).unwrap();
    let mut failures = Vec::new();
    let name = "core";
    {
        let mut e = engine(&plan);
        e.open("/").unwrap();
        let (_, ack) = take(&mut e);
        assert_eq!(e.acknowledge(ack), Verdict::Accepted);
        let mut selected = None;
        for (tab, url) in [("tab-first", "/"), ("tab-second", "/second")] {
            let Answered::Node(Some(button)) =
                e.sync(Question::Find { test_id: tab.into() }).unwrap()
            else {
                panic!("missing {tab}")
            };
            assert_eq!(e.post(Event::Press { node: button }), Verdict::Queued);
            assert_eq!(e.run(), Verdict::Accepted);
            assert_eq!(e.url(), url);
            if let Some(r) = e.take_revision().unwrap() {
                assert_eq!(
                    e.acknowledge(Acknowledgement::new(
                        r.header.session,
                        r.header.revision,
                        r.header.generation,
                    )),
                    Verdict::Accepted
                );
                if tab == "tab-second" {
                    selected = Some(r);
                }
            }
        }
        let url = e.url();
        assert_eq!(e.open(&url).unwrap(), url);
        let extra = e.take_revision().unwrap();
        if let Err(why) = no_republication(extra.as_ref()) {
            failures.push(format!("{name}: {why}"));
        }
        let seed = selected.expect("switching to Second publishes its scene");
        let why = no_republication(Some(&seed)).expect_err("duplicate publication seed");
        eprintln!("{name}: duplicate publication seed refused: {why}");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
