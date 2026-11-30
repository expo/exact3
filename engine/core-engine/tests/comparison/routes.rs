//! Generated route tables and navigation sequences, each run through the core and the
//! current engine through `Engine`: a cold open at a URL, live opens, Back, a completed
//! platform navigation, a handler that writes the router once or several times, and an
//! input posted again, which is a new turn. After every step both engines must agree on
//! the open result, the URL, the verdicts, the turn journal with its indices and the
//! applied scene, and every URL either returns must reopen to itself.
use super::*;
use contract_difftest::rng::Rng;

/// One route row: its name, pattern (`None` for notfound), whether it is a tab and its
/// children.
struct Row {
    name: String,
    pattern: Option<String>,
    tab: bool,
    children: Vec<Row>,
}

/// A generated program: its source, the locations its steps draw from and its steps.
pub struct Drawn {
    pub source: String,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug)]
pub enum Step {
    /// `Engine::open` with this location.
    Open(String),
    /// The host's Back.
    Back,
    /// A completed platform navigation on the shown root.
    Completed,
    /// A typed location delivered to the handler that writes the router.
    Follow(String),
    /// A followed link: the platform's navigation to this location from the URL text, to
    /// the handler when the column declares one and otherwise to `go`. Native hosts only.
    Navigate(String),
    /// Post the next step and run it before the previous step's revision is taken.
    Unpublished(Box<Step>),
    /// A routes-table verb: its argument typed into the verb's field, or a press without one.
    Verb(String, Option<String>),
    /// The previous step's input again: a new turn, refused or not.
    Again(Box<Step>),
    /// `Engine::open` with the URL the host was last told.
    Reopen,
}

/// A pattern under `parent`'s, so a child supplies its parent's parameters; a row at the
/// top is literal.
fn pattern(rng: &mut Rng, parent: &str, taken: &mut Vec<String>) -> String {
    let top = parent == "/";
    loop {
        let mut segments: Vec<&str> = parent.split('/').filter(|s| !s.is_empty()).collect();
        for _ in 0..rng.range(1, 2) {
            let literal = ["a", "b", "item", "x", "A"];
            let param = [":id", ":p", ":q"];
            let p = *rng.pick(&param);
            let segment =
                if !top && !segments.is_empty() && rng.chance(1, 2) && !segments.contains(&p) {
                    p
                } else {
                    *rng.pick(&literal)
                };
            segments.push(segment);
        }
        let p = format!("/{}", segments.join("/"));
        if !taken.contains(&p) {
            taken.push(p.clone());
            return p;
        }
    }
}

fn rows(rng: &mut Rng) -> Vec<Row> {
    let tabs = rng.chance(1, 3);
    let mut taken = vec!["/".to_string()];
    let mut next = 0;
    let mut name = || {
        next += 1;
        format!("r{next}")
    };
    let mut top = vec![Row {
        name: "home".into(),
        pattern: Some("/".into()),
        tab: tabs,
        children: Vec::new(),
    }];
    for _ in 0..rng.range(0, 2) {
        top.push(Row {
            name: name(),
            pattern: Some(pattern(rng, "/", &mut taken)),
            tab: tabs,
            children: Vec::new(),
        });
    }
    for _ in 0..rng.range(1, 4) {
        let parent = rng.below(top.len() as u64) as usize;
        let deeper = rng.chance(1, 3) && !top[parent].children.is_empty();
        let under = if deeper {
            top[parent].children[0].pattern.clone()
        } else {
            top[parent].pattern.clone()
        };
        let child = Row {
            name: name(),
            pattern: Some(pattern(rng, &under.unwrap(), &mut taken)),
            tab: false,
            children: Vec::new(),
        };
        if deeper {
            top[parent].children[0].children.push(child);
        } else {
            top[parent].children.push(child);
        }
    }
    if rng.chance(1, 3) {
        top.push(Row {
            name: "notfound".into(),
            pattern: None,
            tab: false,
            children: Vec::new(),
        });
    }
    top
}

fn render(rows: &[Row], depth: usize, out: &mut String) {
    for row in rows {
        let indent = "  ".repeat(depth + 1);
        match &row.pattern {
            None => writeln!(out, "{indent}notfound").unwrap(),
            Some(p) => {
                let tab = if row.tab { "tab " } else { "" };
                writeln!(out, "{indent}{tab}{} \"{p}\"", row.name).unwrap()
            }
        }
        render(&row.children, depth + 1, out);
    }
}

fn patterns(rows: &[Row], out: &mut Vec<String>) {
    for row in rows {
        out.extend(row.pattern.clone());
        patterns(&row.children, out);
    }
}

fn names(rows: &[Row], out: &mut Vec<String>) {
    for row in rows {
        if row.pattern.is_some() {
            out.push(row.name.clone());
        }
        names(&row.children, out);
    }
}

/// A location drawn from the table's patterns, spelled as a host might hand it over.
fn location(rng: &mut Rng, patterns: &[String]) -> String {
    let pattern = rng.pick(patterns);
    // Values a parameter decodes, two of them to values the table refuses.
    let values = ["1", "x", "a b", "%41", "é", "7", "%2F", "%2E%2E"];
    let mut url: String = pattern
        .split('/')
        .map(|s| {
            if s.starts_with(':') {
                rng.pick(&values).to_string()
            } else {
                s.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("/");
    if url.is_empty() {
        url = "/".into();
    }
    let tail = url.trim_start_matches('/').to_string();
    match rng.below(19) {
        0 => format!("{url}?q=1"),
        1 => format!("{url}#top"),
        2 => format!("{url}/"),
        3 => "/missing/place".into(),
        4 => format!("{url}?b=2&a=1#f"),
        5 => "relative".into(),
        6 => "https://example.com/a".into(),
        7 => url.replace('/', "//"),
        8 => format!("/a/..{url}"),
        9 => format!("/a/..//{tail}"),
        10 => format!("{url}?a=1&q=x%20y"),
        11 => format!("/./{tail}/."),
        12 => format!("/missing/../{tail}?q=2"),
        13 => format!("{url}?q="),
        14 => format!("/missing/..{url}"),
        _ => url,
    }
}

/// The classes of draw passed over, by name, with how many draws of the default run fall
/// in each: a literal location the compiler finds no route for (the handler's other
/// write), a table whose earlier pattern shadows a later one, and a table the location
/// table refuses outside the one seed in eight that keeps it. A draw the compiler refuses
/// for any other reason fails the test, and so does a count that moves.
const PASSED_OVER: [(&str, usize); 3] = [
    ("route-no-match", 276),
    ("route-shadowed", 43),
    ("location-table", 486),
];

/// The first program drawn from `seed` that the compiler accepts, and the class of each
/// draw passed over before it; one seed in eight keeps a table the location table
/// refuses, so both constructors' refusals are compared too.
pub fn drawn_from(seed: u64) -> (Drawn, Vec<String>) {
    let mut passed = Vec::new();
    for attempt in 0.. {
        let d = drawn(&mut Rng::new(seed << 8 | attempt));
        match contract::compile(&d.source) {
            Ok(p) if seed % 8 == 0 || exact_engine_host::canonical_url(&p, None).is_ok() => {
                return (d, passed)
            }
            Ok(_) => passed.push("location-table".into()),
            Err(e) => passed.push(class(&e.to_string())),
        }
    }
    unreachable!("an endless range")
}

/// The class the compiler names in brackets in a refusal.
fn class(refusal: &str) -> String {
    let named = refusal.split_once('[').and_then(|(_, c)| c.split_once(']'));
    named.map_or(refusal, |(c, _)| c).to_string()
}

/// Seed for the rule that a draw the compiler refuses fails the test unless its class is
/// listed: the query form the generator drew before, `searchParam` of the router rather
/// than of its top visit, is refused for a class that is not.
#[test]
fn a_draw_refused_for_an_unlisted_class_is_not_passed_over() {
    let source = "routes nav\n  home \"/\"\ncomponent App\n  view\n    column\n      text searchParam(nav, \"q\") testId=\"q\"\n";
    let refused = contract::compile(source).map(drop).unwrap_err();
    let class = class(&refused.to_string());
    assert!(!PASSED_OVER.iter().any(|(c, _)| *c == class), "{class}");
    let fixed = source.replace("searchParam(nav,", "searchParam(top(nav),");
    assert!(contract::compile(&fixed).is_ok());
}

fn drawn(rng: &mut Rng) -> Drawn {
    let rng = &mut *rng;
    let table = rows(rng);
    let mut source = String::from("routes nav\n");
    render(&table, 0, &mut source);
    let mut all = Vec::new();
    patterns(&table, &mut all);
    let mut screens = Vec::new();
    names(&table, &mut screens);
    let verb = *rng.pick(&["go", "push", "open", "replace"]);
    // The handler may write the router more than once; the last write is the one the turn
    // commits.
    let other = format!(
        "nav = {}(was, \"{}\")",
        rng.pick(&["go", "push"]),
        location(rng, &all)
    );
    let writes = match rng.below(3) {
        0 => format!("    let was = nav\n    {other}\n    nav = {verb}(was, url)\n"),
        1 => format!("    let was = nav\n    nav = {verb}(was, url)\n    {other}\n"),
        _ => format!("    nav = {verb}(nav, url)\n"),
    };
    // Declared query names, so a query the table accepts is drawn too.
    let queries = if rng.chance(1, 2) {
        "      text searchParam(top(nav), \"q\") testId=\"q\"\n      text searchParam(top(nav), \"a\") testId=\"a\"\n"
    } else {
        ""
    };
    let keyed = rng.chance(1, 2);
    // A navigate handler belongs to the navigation root, which the keyed chrome declares.
    let handler = *rng.pick(&["", " navigate=follow"]);
    let handler = if keyed { handler } else { "" };
    let chrome = if keyed {
        " navigationBack=\"back\" navigationKey=`${top(nav).id}`"
    } else {
        ""
    };
    // One visit's row key traps, so the turn that would show it is refused.
    let trap = location(rng, &all);
    write!(
        source,
        "\ncomponent App\n  state one = [1]\n  state hits = 0\n  action follow(url: string)\n    hits = hits + 1\n{writes}  view\n    column{chrome}{handler}\n{queries}      text top(nav).url testId=\"url\"\n      text top(nav).name testId=\"name\"\n      text nav.tab testId=\"tab\"\n      text `${{hits}}` testId=\"hits\"\n      text \"follow\" input=follow testId=\"follow\"\n      for e in stack(nav) key=e.id\n        text `${{e.id}} ${{e.url}}` testId=`visit-${{e.id}}`\n      for x in one key=(top(nav).url == \"{trap}\" ? x / 0 : x)\n        text \"k\"\n"
    )
    .unwrap();
    for screen in screens.iter().take(3) {
        write!(
            source,
            "      if top(nav).name == \"{screen}\"\n        text \"screen {screen}\" testId=\"screen-{screen}\"\n"
        )
        .unwrap();
    }
    let mut steps = vec![Step::Open(location(rng, &all))];
    for _ in 0..rng.range(4, 12) {
        let step = match rng.below(10) {
            0..=2 => Step::Open(location(rng, &all)),
            3..=4 => Step::Back,
            5 => Step::Completed,
            6 if rng.chance(1, 3) => Step::Reopen,
            6 => Step::Navigate(location(rng, &all)),
            _ => Step::Follow(location(rng, &all)),
        };
        let step = if rng.chance(1, 6) {
            Step::Unpublished(Box::new(step))
        } else {
            step
        };
        let again = rng.chance(1, 4) && !matches!(step, Step::Open(_));
        steps.push(step.clone());
        if again {
            steps.push(Step::Again(Box::new(step)));
        }
    }
    Drawn { source, steps }
}

/// What one host answers to a step: the open result or the post and run verdicts.
fn apply<E: Engine + Deadlines>(host: &mut Host<E>, step: &Step) -> String {
    match step {
        Step::Open(url) => format!("{:?}", host.engine.open(url).map_err(|e| e.reason)),
        Step::Back => format!("{:?}", host.send(Event::Back)),
        Step::Completed => {
            let target = host.target();
            let record = Observation::new(
                7,
                target.revision,
                host.scene.header.generation,
                target.node,
                target.generation,
                0,
                Observed::Navigation as u32,
                Phase::Completed as u32,
            );
            let event = Event::Observed {
                record,
                value: Vec::new(),
            };
            format!("{:?}", host.send(event))
        }
        Step::Follow(url) => {
            let event = contract_difftest::script::Event::Type("follow".into(), url.clone());
            format!("{:?}", case_input(host, &event))
        }
        #[cfg(exact_native)]
        Step::Navigate(url) => {
            let Ok(Answered::Node(Some(node))) = host.engine.sync(Question::Find {
                test_id: "url".into(),
            }) else {
                return "no link".into();
            };
            let generation = host.scene.item(node).map_or(0, |i| i.node.generation);
            let event = Event::Native {
                target: exact_scene::Target::new(host.scene.header.revision, node, generation),
                kind: exact_scene::NativeEvent::Navigate,
                request: 1,
                value: url.clone(),
            };
            format!("{:?}", host.send(event))
        }
        #[cfg(not(exact_native))]
        Step::Navigate(url) => format!("{url} is followed on a native host"),
        Step::Unpublished(step) | Step::Again(step) => apply(host, step),
        Step::Reopen => {
            let url = host.engine.url();
            format!("{:?}", host.engine.open(&url).map_err(|e| e.reason))
        }
        Step::Verb(verb, arg) => {
            use contract_difftest::script::Event::{Tap, Type};
            let event = match arg {
                Some(arg) => Type(verb.clone(), arg.clone()),
                None => Tap(verb.clone()),
            };
            format!("{:?}", case_input(host, &event))
        }
    }
}

/// The route facts of the turns this host has not yet read: each turn's cause when it is
/// an open or Back, verdict, writes and URL. They are compared apart from the scene, so a
/// difference in the scene's numbering hides none of them.
fn turn_facts<E: Engine + Deadlines>(host: &Host<E>) -> Vec<String> {
    (host.engine.turns(host.turns).iter())
        .map(|t| {
            let cause = match &t.cause {
                Cause::Open(url) => format!("open {url}"),
                Cause::Event(Event::Back) => "back".into(),
                Cause::Event(_) => "event".into(),
                other => format!("{other:?}"),
            };
            format!("{cause} {:?} {:?} {}", t.verdict, t.writes, t.url)
        })
        .collect()
}

/// One drawn program's comparison: the first route fact that differs, and the run.
pub struct Compared {
    pub facts: Option<String>,
    pub run: Run,
    /// The steps both engines refused at commit.
    pub refused: usize,
    /// The steps the core accepted.
    pub accepted: usize,
    /// The followed links the core accepted.
    pub followed: usize,
    /// Both engines were constructed and ran the steps.
    pub ran: bool,
    /// The accepted steps whose URL carries a declared query that reopens with the value
    /// both engines show.
    pub queried: usize,
}

/// Run one drawn program through both engines; `None` when the census refuses it.
pub fn run(drawn: &Drawn) -> Option<Compared> {
    run_with(drawn, exact_core_link::DYNAMIC)
}

/// As [`run`], the core given `links`.
fn run_with(drawn: &Drawn, links: exact_core_plan::Links) -> Option<Compared> {
    let plan = contract::compile(&drawn.source)
        .unwrap_or_else(|e| panic!("generated source compiles: {e}\n{}", drawn.source));
    let admission = exact_core_link::admit(&plan).unwrap();
    if !admission.missing.is_empty() {
        return None;
    }
    let mut run = Run::default();
    let mut facts = None;
    let core = CoreEngine::selected(&plan, 7, measured(), links).map(|e| Host::new(e, &plan));
    let interim = reference_host(&plan);
    let (mut core, mut interim) = match (core, interim) {
        (Ok(core), Ok(interim)) => (core, interim),
        (core, interim) => {
            // Both constructors refusing, for the same reason, is agreement.
            let (a, b) = (
                core.err(),
                interim
                    .err()
                    .map(|e| e.replace("interim constructor: ", "")),
            );
            if a != b {
                facts = Some(format!("construct: core {a:?}, interim {b:?}"));
            }
            run.compare("construct", "refusal", a, b);
            run.refused = true;
            return Some(Compared {
                facts,
                run,
                refused: 0,
                accepted: 0,
                followed: 0,
                ran: false,
                queried: 0,
            });
        }
    };
    let (mut refused, mut accepted, mut followed, mut ran) = (0, 0, 0, false);
    let mut queried = 0;
    // The declared queries a drawn program shows by test id.
    let declares =
        |name: &str| (drawn.source).contains(&format!("searchParam(top(nav), \"{name}\") testId"));
    for (i, step) in drawn.steps.iter().enumerate() {
        let label = format!("{i} {step:?}");
        let answers = (apply(&mut core, step), apply(&mut interim, step));
        let read = [
            (answers.0.clone(), answers.1.clone()),
            (core.engine.url(), interim.engine.url()),
            (
                format!("{:?}", turn_facts(&core)),
                format!("{:?}", turn_facts(&interim)),
            ),
        ];
        if let Some((a, b)) = read.iter().find(|(a, b)| a != b) {
            facts.get_or_insert_with(|| format!("{label}: core {a}, interim {b}"));
        }
        // Every URL an engine returns or holds reopens to itself under the table.
        let returned = |answer: &str| {
            answer
                .strip_prefix("Ok(\"")
                .and_then(|a| a.strip_suffix("\")"))
                .map(str::to_owned)
        };
        // An engine that never opened holds no URL.
        let held = [core.engine.url(), interim.engine.url()];
        let held = held.into_iter().filter(|url| !url.is_empty());
        for url in held.chain(returned(&answers.0)) {
            let reopened = exact_engine_host::canonical_url(&plan, Some(&url));
            if reopened.as_deref() != Ok(url.as_str()) {
                facts.get_or_insert_with(|| {
                    format!(
                        "{label}: {url} reopens as {:?}",
                        reopened.map_err(|e| e.reason)
                    )
                });
            }
        }
        ran = true;
        refused += usize::from(answers.0.contains("CommitRefused") || answers.0.contains("Table"));
        let took = answers.0.starts_with("Ok(\"") || answers.0.contains("Accepted)");
        accepted += usize::from(took);
        // A declared query in the URL the core holds is the value both engines show, and
        // the URL reopens to itself, so with that value.
        for name in ["q", "a"] {
            let url = core.engine.url();
            let Some(value) = declares(name).then(|| query_value(&url, name)).flatten() else {
                continue;
            };
            let shown = (shown(&mut core, name), shown(&mut interim, name));
            if shown.0.as_deref() != Some(value.as_str()) || shown.0 != shown.1 {
                facts.get_or_insert_with(|| {
                    format!("{label}: {url} carries {name}={value:?}, shown {shown:?}")
                });
            }
            let reopened = exact_engine_host::canonical_url(&plan, Some(&url));
            queried += usize::from(took && reopened.as_deref() == Ok(url.as_str()));
        }
        followed += usize::from(took && matches!(step, Step::Navigate(_)));
        run.compare(&label, "answer", answers.0, answers.1);
        let held = drawn
            .steps
            .get(i + 1)
            .is_some_and(|s| matches!(s, Step::Unpublished(_)));
        if !held {
            run.checkpoint(&label, &mut core, &mut interim);
        }
    }
    Some(Compared {
        facts,
        run,
        refused,
        accepted,
        followed,
        ran,
        queried,
    })
}

/// The decoded value of the query parameter `name` in `url`, when it carries one.
fn query_value(url: &str, name: &str) -> Option<String> {
    let (_, query) = url.split_once('?')?;
    let pair = query
        .split('&')
        .find(|p| p.split('=').next() == Some(name))?;
    let raw = pair.split_once('=').map_or("", |(_, v)| v).as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let hex = raw
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok());
        match (raw[i], hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// The text the node with test id `name` shows.
fn shown<E: Engine + Deadlines>(host: &mut Host<E>, name: &str) -> Option<String> {
    let Ok(Answered::Node(Some(node))) = host.engine.sync(Question::Find {
        test_id: name.into(),
    }) else {
        return None;
    };
    match host.engine.sync(Question::Text { node }) {
        Ok(Answered::Texts(texts)) => Some(texts.concat()),
        _ => None,
    }
}

fn seeds() -> u64 {
    std::env::var("EXACT_ROUTE_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(256)
}

/// A scene difference in a node's generation alone: the engines number a node created and
/// removed between two publications differently, with or without routes
/// (`an_arm_switched_twice_before_a_take_is_numbered_apart`).
fn numbering(detail: &str) -> bool {
    detail.starts_with("node ") && detail.contains(" generation: core ")
}

#[test]
fn generated_routes_agree_with_the_current_engine() {
    let (mut drawn, mut admitted, mut constructed, mut sequences) = (0, 0, 0, 0);
    let (mut turns, mut followed, mut queried) = (0, 0, 0);
    let mut passed = std::collections::BTreeMap::<String, usize>::new();
    let mut apart = std::collections::BTreeSet::new();
    let (mut facts, mut scenes, mut numbered) = (Vec::new(), Vec::new(), Vec::new());
    for seed in 0..seeds() {
        let (case, over) = drawn_from(seed);
        for class in over {
            *passed.entry(class).or_default() += 1;
        }
        drawn += 1;
        let Some(Compared {
            facts: fact,
            run,
            refused: refusals,
            followed: links,
            ran,
            queried: queries,
            ..
        }) = run(&case)
        else {
            continue;
        };
        turns += refusals;
        queried += queries;
        followed += links;
        admitted += 1;
        constructed += usize::from(run.refused);
        sequences += usize::from(ran);
        if let Some(fact) = fact {
            facts.push(format!("seed {seed}: {fact}\n{}", case.source));
        }
        // Every difference at every checkpoint is judged, turn indices included. A node's
        // generation alone is excused only from the checkpoint pinned for that node, and a
        // scene of several measured texts may sum their units.
        for (step, kind, detail) in &run.every {
            let at = step.split(' ').next().and_then(|i| i.parse::<usize>().ok());
            match (*kind, at) {
                // A node is pinned at the first checkpoint its generation differs at, and
                // excused at later ones only for that node.
                ("other", Some(at)) if numbering(detail) => {
                    let node = detail.split(" generation").next().unwrap_or(detail);
                    if apart.insert((seed, node.to_string())) {
                        numbered.push((seed, at));
                    }
                }
                ("summed" | "geometry", _) => {}
                _ => scenes.push(format!(
                    "seed {seed}: {step}\t{kind}\t{detail}\n{}",
                    case.source
                )),
            }
        }
    }
    numbered.dedup();
    let seeds_apart: std::collections::BTreeSet<_> = numbered.iter().map(|(s, _)| *s).collect();
    println!(
        "{drawn} drawn: {constructed} refused by both constructors, {sequences} ran their steps; {turns} steps refused at commit, {followed} links followed, {queried} accepted with a declared query; passed over {passed:?}; {} seeds differ in a route fact, {} differences outside the pinned numbering, {} seeds numbered apart, {} nodes, each from: {numbered:?}",
        facts.len(),
        scenes.len(),
        seeds_apart.len(),
        numbered.len(),
    );
    assert_eq!(admitted, drawn, "every generated route program is admitted");
    let unlisted: Vec<_> = (passed.keys())
        .filter(|c| !PASSED_OVER.iter().any(|(name, _)| name == c))
        .collect();
    assert!(unlisted.is_empty(), "draws refused for {unlisted:?}");
    if seeds() == 256 {
        let listed: std::collections::BTreeMap<_, _> = (PASSED_OVER.iter())
            .filter(|(_, n)| *n > 0)
            .map(|(c, n)| (c.to_string(), *n))
            .collect();
        assert_eq!(passed, listed, "the draws passed over, by class");
    }
    assert!(
        queried > 0,
        "no accepted navigation reopens a declared query"
    );
    assert!(
        facts.is_empty(),
        "{} of {admitted} differ in a route fact:\n{}",
        facts.len(),
        facts.join("\n")
    );
    assert!(
        scenes.is_empty(),
        "{} differences outside the pinned numbering:\n{}",
        scenes.len(),
        scenes.join("\n")
    );
    assert!(turns > 0, "no drawn step was refused at commit");
    #[cfg(exact_native)]
    assert!(followed > 0, "no followed link was accepted");
    if seeds() == 256 {
        assert_eq!(
            numbered, NUMBERED,
            "the checkpoints whose node numbering differs"
        );
    }
}

/// The checkpoints of the default run, by seed and step, at which a node's numbering first
/// differs; a
/// native host also follows links.
#[cfg(not(exact_native))]
const NUMBERED: &[(u64, usize)] = &[
    (30, 11),
    (62, 7),
    (82, 13),
    (85, 10),
    (88, 6),
    (88, 8),
    (88, 9),
    (94, 7),
    (94, 12),
    (94, 13),
    (95, 7),
    (103, 3),
    (103, 6),
    (103, 7),
    (103, 8),
    (108, 6),
    (121, 4),
    (121, 7),
    (140, 12),
    (142, 7),
    (142, 10),
    (142, 11),
    (143, 8),
    (143, 11),
    (144, 8),
    (144, 11),
    (144, 12),
    (158, 6),
    (158, 7),
    (174, 4),
    (174, 7),
    (174, 10),
    (174, 11),
    (183, 8),
    (190, 11),
    (191, 5),
    (196, 10),
    (201, 6),
    (201, 7),
    (201, 9),
    (218, 7),
    (222, 11),
    (223, 9),
    (239, 11),
    (239, 13),
    (247, 7),
    (247, 11),
    (255, 11),
];
#[cfg(exact_native)]
const NUMBERED: &[(u64, usize)] = &[
    (30, 11),
    (62, 7),
    (82, 13),
    (85, 10),
    (88, 6),
    (88, 8),
    (88, 9),
    (94, 7),
    (94, 12),
    (94, 13),
    (95, 7),
    (103, 3),
    (103, 6),
    (103, 7),
    (103, 8),
    (103, 11),
    (108, 6),
    (121, 4),
    (121, 7),
    (121, 12),
    (140, 9),
    (140, 11),
    (142, 7),
    (142, 10),
    (142, 11),
    (143, 11),
    (144, 8),
    (144, 11),
    (144, 12),
    (158, 7),
    (174, 4),
    (174, 7),
    (174, 10),
    (174, 11),
    (183, 8),
    (190, 7),
    (190, 9),
    (190, 11),
    (191, 5),
    (196, 10),
    (201, 6),
    (201, 7),
    (201, 9),
    (218, 7),
    (222, 11),
    (223, 9),
    (239, 11),
    (239, 13),
    (247, 7),
    (247, 11),
    (255, 11),
];

/// Without routes: an arm created by one turn and removed by the next, before a take, is
/// numbered by the current engine and not by the core, so a later node's generation
/// differs. Pinned so that a change to either engine's numbering is seen.
#[test]
fn an_arm_switched_twice_before_a_take_is_numbered_apart() {
    let source = "component App\n  state mode = \"a\"\n  action set(v: string)\n    mode = v\n  view\n    column\n      text \"set\" input=set testId=\"set\"\n      if mode == \"a\"\n        text \"A\"\n      if mode == \"b\"\n        text \"B\"\n      if mode == \"c\"\n        text \"C\"\n";
    let plan = contract::compile(source).unwrap();
    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    let opened = (core.engine.open("/"), interim.engine.open("/"));
    assert_eq!(
        opened.0.map_err(|e| e.reason),
        opened.1.map_err(|e| e.reason)
    );
    run.checkpoint("open", &mut core, &mut interim);
    for v in ["b", "c"] {
        let event = contract_difftest::script::Event::Type("set".into(), v.into());
        let answers = (
            case_input(&mut core, &event),
            case_input(&mut interim, &event),
        );
        assert_eq!(answers.0, answers.1);
    }
    run.checkpoint("c", &mut core, &mut interim);
    assert_eq!(
        run.other.as_deref(),
        Some("c\tnode 4 generation: core 1, interim 2")
    );
}

// Each route rule has its seed beside this file, a patch to the engine that the
// differential refuses on the drawn programs: the routes table admitted at construction
// (`seeds/route-table-unchecked.patch`), every router write admitted
// (`seeds/route-write-unchecked.patch`) and the URL spelt from the top visit
// (`seeds/route-url-spelling.patch`). The rules are the engine's, beside the product's
// route link, so no link takes them out.

#[path = "route_corpus.rs"]
mod route_corpus;

/// Two router writes in one action, the first a location the table refuses: the turn
/// commits the last write, as state's last write wins, on both engines.
#[test]
fn the_last_router_write_of_an_action_is_the_one_committed() {
    let program = |first: &str| {
        format!("routes nav\n  home \"/\"\n  item \"/item/:id\"\ncomponent App\n  state n = 0\n  action both\n    let was = nav\n    nav = go(was, \"{first}\")\n    nav = go(was, \"/item/2\")\n    n = 1\n  view\n    column\n      text top(nav).url testId=\"url\"\n      text `${{n}}` testId=\"n\"\n      button press=both testId=\"both\"\n        text \"both\"\n")
    };
    for first in ["/item/1?x=1", "/item/1#top"] {
        let drawn = Drawn {
            source: program(first),
            steps: vec![Step::Open("/".into()), Step::Verb("both".into(), None)],
        };
        let compared = run(&drawn).unwrap();
        assert_eq!(compared.facts, None, "{first}");
        let other = (compared.run.every.iter()).find(|(_, kind, _)| *kind != "geometry");
        assert_eq!(other, None, "{first}");
        assert_eq!(compared.accepted, 2, "{first}: the action is refused");
    }
}
