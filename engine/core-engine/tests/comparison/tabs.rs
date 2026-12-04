//! Tab panels as apps write them: a navigation root whose tablist names a panel for each
//! tab, each panel holding its tab's stack of routes (LLP 1190 C4). Each drawn plan has two
//! to five tabs whose panels hold text, a count, a field owned by the panel's contents, a
//! scroll view, a request's state and value, a pushed route, a count its contents take when
//! they are made, a collection it lists, the sampled viewport's width and the clock's
//! reading; its panels are listed from the router's tabs or declared one by one. Its
//! schedule first changes what a waiting panel's first making reads (the state its
//! initialiser reads, the collection, the viewport, the clock, its tab's stack and the
//! parameter of the entry on it, the reply to its request) and then selects that panel; it
//! switches tabs, returns to a tab left earlier, switches while a request is pending, types
//! in one panel and comes back to it, scrolls, pushes, goes Back and opens a tab's URL. It
//! runs through the core and the current engine, and after every step both must agree on
//! the applied scene with its roles and states, what `Find` resolves, the turn journal, the
//! URL, the work issued in order and the cancellations. A reply is a step only where a
//! request waits for one: a reply with none to answer fails its schedule.
use super::*;
use contract_difftest::rng::Rng;

#[path = "tabs_schedules.rs"]
mod schedules;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Content {
    Text,
    Count,
    Field,
    Scroll,
    Pending,
    Detail,
    /// A count the panel's contents take when they are made.
    Seeded,
    /// A collection the panel lists.
    Listed,
    /// The sampled viewport's width.
    Wide,
    /// The clock's reading when the panel's contents are made.
    Stamped,
}

#[derive(Clone, Debug)]
enum Step {
    Tab(usize),
    Increment,
    Type(usize, &'static str),
    Scroll(usize),
    Detail(usize),
    Back,
    /// `Engine::open` at the tab's URL, as the platform's forward navigation does.
    Open(usize),
    /// The reply to the newest request not yet answered, which both engines accept.
    Reply,
    /// The reply to a request both engines cancelled, which neither accepts.
    Late,
    /// A press on the node with this test id.
    Press(&'static str),
    /// The listed collection grows by an item.
    More,
    /// One action selects the tab, pushes its detail route and selects the first tab again.
    Deep(usize),
    /// One action selects the tab, replaces its detail route's entry with one of another
    /// parameter and selects the first tab again.
    Redeep(usize),
    /// The clock is read this many milliseconds later.
    Clock(f64),
    /// The viewport takes this width.
    Resize(f32),
    /// A panel still waits: neither engine finds the node of its contents with this test
    /// id.
    Waits(String),
    /// Both engines show this text at the node with this test id.
    Shows(String, String),
}

struct Drawn {
    source: String,
    steps: Vec<Step>,
}

fn url(tab: usize) -> String {
    if tab == 0 {
        "/".into()
    } else {
        format!("/t{tab}")
    }
}

/// What a schedule knows, as it is drawn, of the plan's one request: whether one certainly
/// waits for its reply, and whether the engines certainly cancelled the newest. A request
/// gated on the tab is issued when a tab other than the first is selected and cancelled
/// when the first is; one not gated is issued at boot.
struct Request {
    gated: bool,
    live: bool,
    cancelled: bool,
    /// The request of the gate's present opening was answered.
    spent: bool,
}

impl Request {
    fn new(gated: bool) -> Self {
        Self {
            gated,
            live: !gated,
            cancelled: false,
            spent: false,
        }
    }

    fn after(&mut self, step: &Step) {
        match step {
            Step::Reply => (self.live, self.spent) = (false, true),
            Step::Late => self.cancelled = false,
            _ if !self.gated => {}
            Step::Tab(0) | Step::Open(0) => {
                (self.cancelled, self.live, self.spent) = (self.live, false, false);
            }
            Step::Tab(_) | Step::Open(_) => (self.live, self.cancelled) = (!self.spent, false),
            // Back may return to a tab an open left.
            Step::Back => (self.live, self.cancelled) = (false, false),
            _ => {}
        }
    }

    /// The reply the request can take now.
    fn reply(&self) -> Option<Step> {
        match (self.live, self.cancelled) {
            (true, _) => Some(Step::Reply),
            (_, true) => Some(Step::Late),
            _ => None,
        }
    }
}

/// A schedule as it is drawn, with what it knows of the plan's request.
struct Schedule {
    steps: Vec<Step>,
    request: Option<Request>,
}

impl Schedule {
    fn add(&mut self, step: Step) {
        if let Some(request) = &mut self.request {
            request.after(&step);
        }
        self.steps.push(step);
    }

    fn reply(&self) -> Option<Step> {
        self.request.as_ref().and_then(Request::reply)
    }
}

/// One plan: its tabs' contents, whether its tabs carry `aria-selected`, whether its
/// tablist lists the tabs in reverse, whether its panels share a container of their own,
/// whether the request waits for a tab other than the first, and one tab whose
/// `aria-controls` names no panel. `extra` draws what the first plans did not have (whether
/// the panels are declared one by one, and the contents a first making reads), apart, so
/// that those plans keep the rest of what they drew.
fn draw(rng: &mut Rng, extra: &mut Rng) -> Drawn {
    let tabs = rng.range(2, 5);
    let all = [
        Content::Text,
        Content::Count,
        Content::Field,
        Content::Scroll,
        Content::Pending,
        Content::Detail,
    ];
    let mut contents: Vec<Vec<Content>> = (0..tabs)
        .map(|_| {
            let mut c: Vec<Content> = Vec::new();
            for _ in 0..rng.range(1, 3) {
                let pick = *rng.pick(&all);
                if !c.contains(&pick) {
                    c.push(pick);
                }
            }
            c
        })
        .collect();
    let selected = rng.chance(3, 4);
    let reversed = rng.chance(1, 4);
    let contained = rng.chance(1, 2);
    let gated = rng.chance(1, 3);
    let unnamed = rng.chance(1, 6).then(|| rng.below(tabs as u64) as usize);
    let declared = extra.chance(1, 4);
    // The compiler refuses a route in a declared panel no tab names.
    let unnamed = unnamed.filter(|_| !declared);
    for c in &mut contents {
        for (kind, one_in) in [
            (Content::Seeded, 2),
            (Content::Listed, 3),
            (Content::Wide, 4),
        ] {
            if extra.chance(1, one_in) {
                c.push(kind);
            }
        }
    }
    // Drawn after everything the plans before it drew, so that they keep it.
    for c in &mut contents {
        if extra.chance(1, 3) {
            c.push(Content::Stamped);
        }
    }
    let has = |c: Content| contents.iter().any(|t| t.contains(&c));
    let mut s = String::from("routes nav\n");
    for (t, c) in contents.iter().enumerate() {
        writeln!(s, "  tab t{t} \"{}\"", url(t)).unwrap();
        if c.contains(&Content::Detail) {
            writeln!(s, "    d{t} \"/d{t}/:id\"").unwrap();
        }
    }
    // Without a declared notfound route the compiler draws one with an image.
    s.push_str("  notfound\nshape Info\n  value: string\nsource load() as shape Info\n  url \"https://tabs.example/info\"\n");
    if has(Content::Wide) {
        s.push_str("shape Window\n  width: number\n  height: number\n");
    }
    s.push_str("component App\n  state count = 0\n");
    if has(Content::Listed) {
        s.push_str("  state items = [\"a\"]\n");
    }
    if has(Content::Pending) {
        let when = if gated { " when nav.tab != \"t0\"" } else { "" };
        writeln!(
            s,
            "  resource info = load(){when} as shape Info else empty()"
        )
        .unwrap();
    }
    if has(Content::Wide) {
        s.push_str("  resource window = exactViewport() as shape Window\n");
    }
    s.push_str("  action pick(name: string)\n    nav = select(nav, name)\n  action increment\n    count = count + 1\n  action detail(path: string)\n    nav = push(nav, path)\n");
    if has(Content::Listed) {
        s.push_str("  action more\n    items = [\"a\", \"b\"]\n");
    }
    if has(Content::Detail) {
        s.push_str("  action deep(name: string, path: string)\n    nav = select(push(select(nav, name), path), \"t0\")\n  action redeep(name: string, path: string)\n    nav = select(replace(select(nav, name), path), \"t0\")\n");
    }
    s.push_str("  view\n    main navigationKey=`${top(nav).id}` navigationBack=\"back\" position=\"relative\" width=320 height=480\n");
    s.push_str("      row role=\"tablist\"\n");
    let order: Vec<usize> = if reversed {
        (0..tabs).rev().collect()
    } else {
        (0..tabs).collect()
    };
    for t in order {
        let controls = if unnamed == Some(t) {
            "panel-x".to_owned()
        } else {
            format!("panel-t{t}")
        };
        let state = if selected {
            format!(" aria-selected=(nav.tab == \"t{t}\")")
        } else {
            String::new()
        };
        writeln!(s, "        button role=\"tab\" aria-controls=\"{controls}\"{state} press=pick(\"t{t}\") testId=\"tab-{t}\"\n          text \"T{t}\"").unwrap();
    }
    s.push_str("      button press=increment testId=\"increment\"\n        text `${count}`\n");
    if has(Content::Listed) {
        s.push_str("      button press=more testId=\"more\"\n        text \"More\"\n");
    }
    for (t, c) in contents.iter().enumerate() {
        if c.contains(&Content::Detail) {
            writeln!(s, "      button press=deep(\"t{t}\", \"/d{t}/one\") testId=\"deep-{t}\"\n        text \"Deep {t}\"\n      button press=redeep(\"t{t}\", \"/d{t}/two\") testId=\"redeep-{t}\"\n        text \"Redeep {t}\"").unwrap();
        }
    }
    let mut indent = "      ".to_owned();
    if contained {
        s.push_str("      column position=\"relative\" width=320 height=400\n");
        indent.push_str("  ");
    }
    // The panels are listed from the router's tabs, each holding every tab's contents
    // under its own route's name, or declared one by one, each holding its own.
    let panels: Vec<(String, Vec<usize>)> = if declared {
        (0..tabs)
            .map(|t| {
                let panel = format!("{indent}column position=\"absolute\" inset=0 role=\"tabpanel\" id=\"panel-t{t}\"\n{indent}  for tab in nav.tabs.filter(x => x.name == \"t{t}\") key=tab.name\n");
                (panel, vec![t])
            })
            .collect()
    } else {
        let panel = format!("{indent}for tab in nav.tabs key=tab.name\n{indent}  column position=\"absolute\" inset=0 role=\"tabpanel\" id=`panel-${{tab.name}}`\n");
        vec![(panel, (0..tabs).collect())]
    };
    for (panel, held) in panels {
        s.push_str(&panel);
        writeln!(s, "{indent}    for entry in tab.stack key=entry.id\n{indent}      column navigationKey=`${{entry.id}}` position=\"absolute\" inset=0").unwrap();
        let at = format!("{indent}        ");
        for t in held {
            let c = &contents[t];
            writeln!(s, "{at}if entry.name == \"t{t}\"").unwrap();
            for item in c {
                let line = match item {
                    Content::Text => format!("text \"Panel {t}\" testId=\"label-{t}\""),
                    Content::Count => format!("text `${{count}} in {t}` testId=\"count-{t}\""),
                    Content::Field => format!("Draft(name=\"{t}\")"),
                    Content::Scroll => format!("scroll height=60 testId=\"scroll-{t}\"\n{at}    column height=240\n{at}      text \"Rows of {t}\""),
                    Content::Pending => format!("text `${{pending(info)}} ${{info.value}} {t}` testId=\"pending-{t}\""),
                    Content::Detail => format!("button press=detail(\"/d{t}/in\") testId=\"detail-{t}\"\n{at}    text \"Open {t}\""),
                    Content::Seeded => format!("Seeded(start=count, name=\"{t}\")"),
                    Content::Listed => format!("for item in items key=item\n{at}    text `${{item}} listed {t}` height=20 testId=`listed-{t}-${{item}}`"),
                    Content::Wide => format!("text `${{window.width}} wide {t}` height=20 testId=\"wide-{t}\""),
                    Content::Stamped => format!("Stamped(name=\"{t}\")"),
                };
                writeln!(s, "{at}  {line}").unwrap();
            }
            if c.contains(&Content::Detail) {
                writeln!(
                    s,
                    "{at}if entry.name == \"d{t}\"\n{at}  text `Detail ${{entry.params.id}} of {t}` testId=\"shown-d{t}\""
                )
                .unwrap();
            }
        }
    }
    s.push_str("component Draft\n  props\n    name: string\n  state draft = \"\"\n  action edit(value: string)\n    draft = value\n  view\n    input aria-label=\"Draft\" value=draft input=edit testId=`field-${name}`\n");
    s.push_str("component Seeded\n  props\n    start: number\n    name: string\n  state n = start\n  view\n    text `${n} seeded ${name}` height=20 testId=`seeded-${name}`\n");
    s.push_str("component Stamped\n  props\n    name: string\n  state stamp = performanceNow()\n  view\n    text `${stamp} stamped ${name}` height=20 testId=`stamped-${name}`\n");
    let mut schedule = Schedule {
        steps: Vec::new(),
        request: has(Content::Pending).then(|| Request::new(gated)),
    };
    // A panel waits at boot when a tab names it, the first tab's panel holds the opening
    // route and the selection stops there.
    let waits =
        |t: usize| t != 0 && (selected || !reversed) && unnamed != Some(0) && unnamed != Some(t);
    let reads = |c: Content| -> Vec<usize> {
        let reader = |t: &usize| waits(*t) && contents[*t].contains(&c);
        (0..tabs).filter(reader).collect()
    };
    // What a waiting panel's first making reads changes before that panel's tab is first
    // selected: the state its initialiser reads, the collection it lists, the viewport it
    // samples, the clock, its tab's stack with its entry's parameter and the reply to its
    // request. Each such panel is then selected, and shows what its making read.
    let mut first: Vec<(usize, Step)> = Vec::new();
    // The texts of these contents have a height of their own: a panel stacks as many
    // measured texts as the plans drawn before them did.
    let kinds = [
        (Content::Seeded, Step::Increment, "seeded-", "", "1 seeded "),
        (Content::Listed, Step::More, "listed-", "-b", "b listed "),
        (Content::Wide, Step::Resize(300.), "wide-", "", "300 wide "),
        (
            Content::Stamped,
            Step::Clock(47.),
            "stamped-",
            "",
            "47 stamped ",
        ),
    ];
    for (kind, change, id, item, text) in kinds {
        let readers = reads(kind);
        for &t in &readers {
            schedule.add(Step::Waits(format!("{id}{t}{item}")));
            let shows = Step::Shows(format!("{id}{t}{item}"), format!("{text}{t}"));
            first.push((t, shows));
        }
        if !readers.is_empty() {
            schedule.add(change);
        }
    }
    let deep = reads(Content::Detail).first().copied();
    if let Some(t) = deep {
        schedule.add(Step::Waits(format!("detail-{t}")));
        schedule.add(Step::Deep(t));
        schedule.add(Step::Waits(format!("detail-{t}")));
        // The entry prepared is replaced while the panel still waits: the panel shows the
        // parameter of the entry it is made with.
        schedule.add(Step::Redeep(t));
        schedule.add(Step::Waits(format!("detail-{t}")));
        let shows = Step::Shows(format!("shown-d{t}"), format!("Detail two of {t}"));
        first.push((t, shows));
    }
    // A gated request is issued by the selection of another tab that leaves this one
    // waiting: one whose tab names its panel, and, where no tab says which is selected, an
    // earlier one, as the selection then makes each waiting panel before the one it wants.
    let other = |t: usize| {
        let leaves = |k: &usize| *k != t && unnamed != Some(*k) && (selected || *k < t);
        (1..tabs).find(leaves)
    };
    let replied = reads(Content::Pending).first().copied();
    let replied = replied.filter(|&t| !gated || other(t).is_some());
    if let Some(t) = replied {
        if gated {
            schedule.add(Step::Tab(other(t).unwrap()));
        }
        schedule.add(Step::Waits(format!("pending-{t}")));
        schedule.add(Step::Reply);
        let shows = Step::Shows(format!("pending-{t}"), format!("false v {t}"));
        first.push((t, shows));
    }
    let changed = !first.is_empty();
    while let Some(&(t, _)) = first.first() {
        schedule.add(Step::Tab(t));
        let (here, rest) = first.into_iter().partition(|(of, _)| *of == t);
        first = rest;
        for (_, shows) in Vec::from_iter::<Vec<_>>(here) {
            schedule.add(shows);
        }
        if deep == Some(t) {
            schedule.add(Step::Back);
        }
    }
    if changed {
        schedule.add(Step::Tab(0));
    }
    // Every schedule switches away and back, types and returns where a panel has a field,
    // switches while the request waits, and pushes and goes Back where a tab has a route.
    schedule.add(Step::Tab(1));
    schedule.add(Step::Tab(0));
    let with = |c: Content| contents.iter().position(|t| t.contains(&c));
    if let Some(t) = with(Content::Field) {
        for step in [
            Step::Tab(t),
            Step::Type(t, "typed"),
            Step::Tab((t + 1) % tabs),
            Step::Tab(t),
        ] {
            schedule.add(step);
        }
    }
    if has(Content::Pending) {
        schedule.add(Step::Tab(tabs - 1));
        schedule.add(Step::Tab(0));
        if let Some(reply) = schedule.reply() {
            schedule.add(reply);
        }
    }
    if let Some(t) = with(Content::Detail) {
        for step in [
            Step::Tab(t),
            Step::Detail(t),
            Step::Tab((t + 1) % tabs),
            Step::Tab(t),
            Step::Back,
        ] {
            schedule.add(step);
        }
    }
    for _ in 0..rng.range(4, 10) {
        let t = rng.below(tabs as u64) as usize;
        // A step at a tab without what it acts on goes to the first tab that has it.
        let of = |c: Content| match contents[t].contains(&c) {
            true => Some(t),
            false => with(c),
        };
        let step = match rng.weighted(&[6, 1, 2, 1, 2, 2, 1, 1]) {
            0 => Some(Step::Tab(t)),
            1 => Some(Step::Increment),
            2 => {
                let text = *rng.pick(&["a", "", "more"]);
                of(Content::Field).map(|t| Step::Type(t, text))
            }
            3 => of(Content::Scroll).map(Step::Scroll),
            4 => of(Content::Detail).map(Step::Detail),
            5 => Some(Step::Back),
            6 => Some(Step::Open(t)),
            _ => schedule.reply(),
        };
        schedule.add(step.unwrap_or(Step::Tab(t)));
    }
    Drawn {
        source: s,
        steps: schedule.steps,
    }
}

/// What a host answers to a step; a reply spends the newest of `work`.
fn apply<E: Engine + Deadlines>(
    host: &mut Host<E>,
    step: &Step,
    work: &mut Vec<E::Capability>,
) -> String {
    use contract_difftest::script::Event::{Tap, Type};
    let tap = |host: &mut Host<E>, id: String| format!("{:?}", case_input(host, &Tap(id)));
    match step {
        Step::Tab(t) => tap(host, format!("tab-{t}")),
        Step::Increment => tap(host, "increment".into()),
        Step::More => tap(host, "more".into()),
        Step::Deep(t) => tap(host, format!("deep-{t}")),
        Step::Redeep(t) => tap(host, format!("redeep-{t}")),
        Step::Clock(ms) => format!("{:?}", host.send(Event::Clock { by_ms: Some(*ms) })),
        Step::Detail(t) => tap(host, format!("detail-{t}")),
        Step::Press(id) => tap(host, (*id).into()),
        Step::Type(t, text) => format!(
            "{:?}",
            case_input(host, &Type(format!("field-{t}"), (*text).into()))
        ),
        Step::Scroll(t) => {
            let found = host.engine.sync(Question::Find {
                test_id: format!("scroll-{t}"),
            });
            let Ok(Answered::Node(Some(node))) = found else {
                return format!("{found:?}");
            };
            let event = Event::Scroll {
                node,
                motion: SCROLLED,
                position: None,
            };
            format!("{:?}", host.send(event))
        }
        Step::Back => format!("{:?}", host.send(Event::Back)),
        Step::Open(t) => format!("{:?}", host.engine.open(&url(*t)).map_err(|e| e.reason)),
        Step::Resize(width) => {
            let viewport = Viewport {
                width: *width,
                ..VIEWPORT
            };
            format!("{:?}", host.engine.resize(viewport))
        }
        Step::Waits(id) => format!("{:?}", generated::find(host, id)),
        Step::Shows(id, _) => {
            let node = generated::find(host, id);
            format!("{:?}", node.and_then(|n| host.scene.content_name(n)))
        }
        Step::Reply | Step::Late => match work.pop() {
            Some(cap) => {
                let reply = Reply::Response {
                    status: 200,
                    headers: vec![("content-type".into(), "application/json".into())],
                    body: br#"{"value":"v"}"#.to_vec(),
                };
                let verdict = host.engine.deliver(&cap, reply);
                format!("{verdict:?} {:?}", host.engine.run())
            }
            None => NO_REQUEST.into(),
        },
    }
}

/// What a reply answers where no request waits for one.
const NO_REQUEST: &str = "no request";

/// What a step requires of each engine's answer, beyond that the two agree: a reply has a
/// request to answer and is accepted, a late one has a request and is not, a waiting panel's
/// contents are not found, and a shown text is the one named.
fn required(step: &Step, answer: &str) -> Result<(), String> {
    let accepted = answer.starts_with("Accepted");
    let held = match step {
        Step::Reply => accepted,
        Step::Late => answer != NO_REQUEST && !accepted,
        Step::Waits(_) => answer == "None",
        Step::Shows(_, text) => answer == format!("{:?}", Some(text)),
        _ => true,
    };
    match held {
        true => Ok(()),
        false => Err(format!("{step:?} requires another answer than {answer}")),
    }
}

/// Where a step scrolls tab `t`'s scroller, in points.
const SCROLLED: ScrollMotion = ScrollMotion::Offset(30.);

/// The named difference of a scroll of tab `t`'s scroller, where the engines' two rules
/// answer it unlike (`session.difference.tabbed-scroll`).
fn unlike(
    core: &mut Host<impl Engine + Deadlines>,
    interim: &mut Host<impl Engine + Deadlines>,
    t: usize,
) -> Result<Option<scrolled::Scroll>, String> {
    let id = format!("scroll-{t}");
    let (a, b) = (generated::find(core, &id), generated::find(interim, &id));
    let (Some(a), Some(b)) = (a, b) else {
        return Ok(None);
    };
    scrolled::Scroll::read((core, a), (interim, b), SCROLLED, false)
}

/// The target of the plans' request, whose capabilities are kept for its replies.
const REQUEST: &str = "info";

/// The work a host issued since the last step: each one's target, method and URL, the
/// request's capability kept for a later reply.
fn issued<E: Engine + Deadlines>(host: &mut Host<E>, caps: &mut Vec<E::Capability>) -> Vec<String> {
    (host.engine.take_work().into_iter())
        .map(|w| {
            let line = format!("{} {} {}", w.target, w.method, w.url);
            if w.target == REQUEST {
                caps.push(w.capability);
            }
            line
        })
        .collect()
}

/// The capabilities of the request among the work a host's checkpoints took.
fn requests<E: Engine + Deadlines>(host: &mut Host<E>) -> Vec<E::Capability> {
    let kept = std::mem::take(&mut host.issued).into_iter();
    kept.filter(|(target, _)| target == REQUEST)
        .map(|(_, capability)| capability)
        .collect()
}

/// One drawn plan through both engines: `None` when the core refuses it, with its keys.
fn compare(drawn: &Drawn) -> Result<Run, Vec<String>> {
    compare_counted(drawn, &mut BTreeMap::new())
}

/// As [`compare`], each step's answer counted by the step's kind.
fn compare_counted(
    drawn: &Drawn,
    answers: &mut BTreeMap<String, usize>,
) -> Result<Run, Vec<String>> {
    let plan = contract::compile(&drawn.source)
        .unwrap_or_else(|e| panic!("drawn source compiles: {e}\n{}", drawn.source));
    let admission = exact_core_link::admit(&plan).unwrap();
    if !admission.missing.is_empty() {
        return Err(admission.missing.into_keys().collect());
    }
    let mut run = Run::default();
    let (mut core, mut interim) = match hosts(&plan, false) {
        Ok(pair) => pair,
        Err(error) => {
            run.difference("construct", error);
            return Ok(run);
        }
    };
    open(&mut run, &mut core, &mut interim);
    // The opening checkpoint compared the work issued at boot; its capabilities are kept
    // for the replies.
    let (mut a, mut b) = (requests(&mut core), requests(&mut interim));
    for (i, step) in drawn.steps.iter().enumerate() {
        let label = format!("{i} {step:?}");
        // What the two engines' rules say of a scroll under tabs.
        let scroll = match step {
            Step::Scroll(t) => unlike(&mut core, &mut interim, *t),
            _ => Ok(None),
        };
        let answered = (
            apply(&mut core, step, &mut a),
            apply(&mut interim, step, &mut b),
        );
        for answer in [&answered.0, &answered.1] {
            if let Err(unmet) = required(step, answer) {
                run.difference(&label, unmet);
            }
        }
        let kind = format!("{step:?}");
        let kind = kind.split(['(', ' ']).next().unwrap_or_default();
        let outcome = answered.1.split(['(', ' ']).find(|w| !w.is_empty());
        *answers
            .entry(format!("{kind} {}", outcome.unwrap_or_default()))
            .or_insert(0) += 1;
        match scroll {
            Ok(Some(scroll)) => {
                let computed = scroll.computed().map(|verdicts| format!("{verdicts:?}"));
                let of = [answered.0, answered.1];
                if of == computed {
                    run.scroll = Some(scroll);
                } else {
                    run.difference(&label, format!("answered {of:?}, computed {computed:?}"));
                }
            }
            Ok(None) => run.compare(&label, "answer", answered.0, answered.1),
            Err(why) => run.difference(&label, why),
        }
        let work = (issued(&mut core, &mut a), issued(&mut interim, &mut b));
        run.compare(&label, "work in order", work.0, work.1);
        run.checkpoint(&label, &mut core, &mut interim);
        core.issued.clear();
        interim.issued.clear();
    }
    Ok(run)
}

const PLANS: u64 = 64;

/// The drawn plans, in order.
fn family() -> impl Iterator<Item = Drawn> {
    (0..PLANS).map(|seed| draw(&mut Rng::new(0x7ab5 + seed), &mut Rng::new(0x51a7 + seed)))
}

/// The drawn plans that show the named difference of a tabbed scroll, and their scrolls
/// that do. The native catalogue's two rules are one.
const NAMED: [usize; 2] = if cfg!(exact_native) { [0, 0] } else { [12, 13] };

/// Every drawn plan is admitted and agrees with the current engine at every step, within
/// the layout unit of a measured text, but for a tabbed scroll the engines' two rules
/// answer unlike, each held to its witness.
#[test]
fn drawn_tab_panels_agree_with_the_current_engine() {
    let (mut refused, mut agreed, mut unit, mut steps) = (BTreeMap::new(), 0, 0, 0);
    let mut named = [0, 0];
    let (mut differed, mut answers) = (Vec::new(), BTreeMap::new());
    for (seed, drawn) in family().enumerate() {
        steps += drawn.steps.len();
        match compare_counted(&drawn, &mut answers) {
            Err(keys) => {
                for key in keys {
                    *refused.entry(key).or_insert(0) += 1;
                }
            }
            Ok(run) => match run.class() {
                0 => agreed += 1,
                1 => unit += 1,
                _ if run.other.is_none() && run.summed.is_none() => {
                    named = [named[0] + 1, named[1] + run.named()];
                }
                _ => differed.push(format!(
                    "seed {seed}: {}\n{}",
                    run.other.or(run.summed).unwrap_or_default(),
                    drawn.source
                )),
            },
        }
    }
    println!(
        "{PLANS} plans, {steps} steps: {agreed} equal, {unit} within the unit, {} differ, {named:?} by name, refused {refused:?}",
        differed.len()
    );
    println!("answers by step: {answers:?}");
    assert!(refused.is_empty(), "refused: {refused:?}");
    assert!(differed.is_empty(), "{}", differed.join("\n"));
    assert_eq!(named, NAMED, "plans and scrolls that differ by name");
}

/// How many drawn plans have each kind of step that changes what a waiting panel's first
/// making reads, and how many such steps there are: the kinds are drawn, not listed.
#[test]
fn the_drawn_family_changes_what_a_waiting_panel_reads() {
    let mut kinds: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let (mut declared, mut waits, mut changed) = (0, 0, 0);
    for drawn in family() {
        declared += usize::from(drawn.source.contains("id=\"panel-t0\""));
        let mut seen = Vec::new();
        for pair in drawn.steps.windows(2) {
            // The change follows the last check that its reader still waits.
            let kind = match pair {
                [Step::Waits(id), Step::Increment] if id.starts_with("seeded") => "state",
                [Step::Waits(id), Step::More] if id.starts_with("listed") => "collection",
                [Step::Waits(id), Step::Resize(_)] if id.starts_with("wide") => "viewport",
                [Step::Waits(id), Step::Deep(_)] if id.starts_with("detail") => "route",
                [Step::Waits(id), Step::Redeep(_)] if id.starts_with("detail") => "parameter",
                [Step::Waits(id), Step::Clock(_)] if id.starts_with("stamped") => "clock",
                [Step::Waits(id), Step::Reply] if id.starts_with("pending") => "reply",
                _ => continue,
            };
            let count = kinds.entry(kind).or_default();
            count.1 += 1;
            if !seen.contains(&kind) {
                seen.push(kind);
                count.0 += 1;
            }
        }
        changed += usize::from(!seen.is_empty());
        waits += (drawn.steps.iter())
            .filter(|s| matches!(s, Step::Waits(_)))
            .count();
    }
    println!("kinds (plans, steps): {kinds:?}; {changed} plans change what a waiting panel reads; {declared} plans declare their panels; {waits} waiting checks");
    let kinds_drawn = [
        "state",
        "collection",
        "viewport",
        "route",
        "parameter",
        "clock",
        "reply",
    ];
    for kind in kinds_drawn {
        assert!(
            kinds.get(kind).is_some_and(|k| k.0 >= 4),
            "{kind}: {kinds:?}"
        );
    }
    assert!(declared >= 8, "{declared}");
}

/// Three tabs whose third panel holds `rows` texts, its panels in a container of their own
/// or beside the tablist.
fn sized(rows: usize, contained: bool) -> String {
    let mut s = String::from("routes nav\n  tab t0 \"/\"\n  tab t1 \"/t1\"\n  tab t2 \"/t2\"\n  notfound\ncomponent App\n  action pick(name: string)\n    nav = select(nav, name)\n  view\n    main navigationKey=`${top(nav).id}` navigationBack=\"back\" position=\"relative\" width=320 height=480\n      row role=\"tablist\"\n");
    for t in 0..3 {
        writeln!(s, "        button role=\"tab\" aria-controls=\"panel-t{t}\" aria-selected=(nav.tab == \"t{t}\") press=pick(\"t{t}\") testId=\"tab-{t}\"\n          text \"T{t}\"").unwrap();
    }
    let mut indent = "      ".to_owned();
    if contained {
        s.push_str("      column position=\"relative\" width=320 height=400\n");
        indent.push_str("  ");
    }
    writeln!(s, "{indent}for tab in nav.tabs key=tab.name\n{indent}  column position=\"absolute\" inset=0 role=\"tabpanel\" id=`panel-${{tab.name}}`\n{indent}    for entry in tab.stack key=entry.id\n{indent}      column navigationKey=`${{entry.id}}` position=\"absolute\" inset=0").unwrap();
    for t in 0..3 {
        writeln!(s, "{indent}        if entry.name == \"t{t}\"").unwrap();
        let n = if t == 2 { rows } else { 1 };
        for i in 0..n {
            writeln!(s, "{indent}          text \"Row {i} of {t}\"").unwrap();
        }
    }
    s
}

/// The work the core counts for a turn, `[rows rendered, rows reconciled, bindings run,
/// keys compared, sites projected]`, with the third panel holding 1, 16 and 128 rows: the
/// tabs of `made` are pressed first, in that order, then those of `counted`, and the last
/// press is counted.
fn tab_work(contained: bool, made: &[usize], counted: &[usize]) -> Vec<[u64; 5]> {
    use contract_difftest::script::Event::Tap;
    [1, 16, 128]
        .map(|rows| {
            let plan = contract::compile(&sized(rows, contained)).unwrap();
            let engine = CoreEngine::new(&plan, 7, measured()).unwrap();
            let mut core = Host::new(engine, &plan);
            core.engine.open("/").unwrap();
            core.receive().unwrap();
            let mut before = core.engine.table_work().unwrap();
            for t in made.iter().chain(counted) {
                before = core.engine.table_work().unwrap();
                case_input(&mut core, &Tap(format!("tab-{t}"))).unwrap();
                core.receive().unwrap();
            }
            let after = core.engine.table_work().unwrap();
            [
                after.rows_rendered - before.rows_rendered,
                after.rows_reconciled - before.rows_reconciled,
                after.bindings_run - before.bindings_run,
                after.keys_compared - before.keys_compared,
                after.sites_projected - before.sites_projected,
            ]
        })
        .to_vec()
}

/// The awaited row a native catalogue's reading stands under: there a turn of a plan with
/// a navigation root publishes from the whole projection, so its projected sites grow with
/// every row.
const NATIVE_ROUTE: &str = "cost.native-route-projection";

/// Whether `table` holds that row for a catalogue, which it does only for a native one.
fn stands(table: &str, native: bool) -> bool {
    let named = |line: &str| line.split('\t').next() == Some(NATIVE_ROUTE);
    native && table.lines().any(named)
}

/// Whether the awaited table still holds that row for this catalogue. While it does, a
/// native catalogue is held to the numbers recorded here; once it is deleted, to the flat
/// result every other catalogue owes. A release build counts no work, so every reading is
/// zero there and flat in any catalogue.
fn awaited_route() -> bool {
    let table = include_str!("../../../core-plan/tests/awaited.tsv");
    stands(table, cfg!(exact_native) && cfg!(debug_assertions))
}

/// What a turn's five counters at 1, 16 and 128 texts must be. Where the row does not
/// apply (`awaited` false) they are one tuple at every size. Where it does they are
/// `recorded` exactly, so that the native cost cannot move unseen: a reading that costs
/// more fails under the row's name, and one that costs less fails too and asks for the
/// row's deletion, after which the flat result is demanded.
fn reading(awaited: bool, work: &[[u64; 5]], recorded: &[[u64; 5]; 3]) -> Result<(), String> {
    if !awaited {
        return match work.iter().all(|w| *w == work[0]) {
            true => Ok(()),
            false => Err(format!(
                "a turn grows with a panel it does not touch: {work:?}"
            )),
        };
    }
    let pairs = || work.iter().flatten().zip(recorded.iter().flatten());
    let more = pairs().any(|(now, was)| now > was) || work.len() != recorded.len();
    let less = pairs().any(|(now, was)| now < was);
    let moved = match (more, less) {
        (false, false) => return Ok(()),
        (true, _) => "costs more than the row records",
        (false, true) => "costs less than the row records: delete the row from awaited.tsv and its numbers from this test, which then holds this catalogue to the flat result",
    };
    Err(format!(
        "{NATIVE_ROUTE}: a native catalogue {moved}: {work:?}, recorded {recorded:?}"
    ))
}

/// A switch between made tabs in a native catalogue, its panels in a container of their
/// own and beside the tablist, with the third panel holding 1, 16 and 128 texts.
const NATIVE_SWITCH: [[[u64; 5]; 3]; 2] = [
    [[0, 0, 4, 3, 18], [0, 0, 4, 3, 33], [0, 0, 4, 3, 145]],
    [[0, 0, 4, 3, 17], [0, 0, 4, 3, 32], [0, 0, 4, 3, 144]],
];

/// Once every panel is made, a switch from the first tab to the second renders and
/// reconciles no row, and its bindings, keys and sites do not grow with the third panel,
/// which it neither leaves nor enters: it compares each tab's key and runs the bindings
/// of the tabs' selected state and the root's key. A native catalogue, while its awaited
/// row stands, is held to its recorded reading instead.
#[test]
fn a_switch_between_made_tabs_does_not_grow_with_another_panel() {
    let mut moved = Vec::new();
    for (contained, recorded) in [true, false].into_iter().zip(&NATIVE_SWITCH) {
        let work = tab_work(contained, &[1, 2, 0], &[1]);
        println!("switch contained={contained}: {work:?}");
        if awaited_route() {
            let held = reading(true, &work, recorded);
            moved.extend(held.err().map(|e| format!("contained={contained}: {e}")));
            continue;
        }
        assert!(work.iter().all(|w| *w == work[0]), "{contained}: {work:?}");
        assert_eq!(work[0][..2], [0, 0], "{contained}: {work:?}");
    }
    assert!(moved.is_empty(), "{moved:?}");
}

/// The reading's judgement, on readings made up for it: the recorded one passes while the
/// row stands, one site more or one site fewer does not, and without the row only the flat
/// result passes. The row stands for a native catalogue while the table names it.
#[test]
fn a_native_reading_is_held_exactly_while_its_row_stands() {
    let table = format!("layout.depth\tan input\n{NATIVE_ROUTE}\tan input\twhat closes it\n");
    assert!(stands(&table, true), "the row is not found in its table");
    let other = stands(&table, false);
    assert!(!other, "the row holds a catalogue it does not name");
    let deleted = stands("layout.depth\tan input\n", true);
    assert!(!deleted, "a deleted row still holds its catalogue");
    let recorded = [[0, 0, 2, 2, 7], [0, 0, 2, 2, 11], [0, 0, 2, 2, 40]];
    let flat = [[0, 0, 2, 2, 1]; 3];
    assert_eq!(reading(true, &recorded, &recorded), Ok(()));
    let (mut worse, mut better) = (recorded, recorded);
    worse[2][4] += 1;
    better[2][4] -= 1;
    let refused = |work: &[[u64; 5]; 3]| reading(true, work, &recorded).err();
    let worse = refused(&worse).expect("a reading that costs more passes");
    assert!(worse.starts_with(NATIVE_ROUTE) && worse.contains("costs more"));
    for less in [better, flat] {
        let less = refused(&less).expect("a reading that costs less passes");
        assert!(less.starts_with(NATIVE_ROUTE) && less.contains("delete the row"));
    }
    let grows = reading(false, &recorded, &recorded);
    assert!(
        grows.is_err(),
        "without its row a reading that grows passes"
    );
    assert_eq!(reading(false, &flat, &recorded), Ok(()));
}

/// A tab added to the tablist and selected in one action makes its panel in that turn:
/// the kept rows render the new occurrence, which leaves the panel waiting, and the turn
/// renders whole, where the selection makes it.
#[test]
fn a_tab_added_and_selected_in_one_action_is_made_in_that_turn() {
    let mut source = String::from("routes nav\n  tab t0 \"/\"\n  tab t1 \"/t1\"\n  tab t2 \"/t2\"\n  notfound\ncomponent App\n  state shown = [\"t0\", \"t1\"]\n  action pick(name: string)\n    nav = select(nav, name)\n  action add\n    shown = [\"t0\", \"t1\", \"t2\"]\n    nav = select(nav, \"t2\")\n  view\n    main navigationKey=`${top(nav).id}` navigationBack=\"back\" position=\"relative\" width=320 height=480\n      row role=\"tablist\"\n");
    for t in 0..3 {
        writeln!(source, "        button role=\"tab\" aria-controls=\"panel-t{t}\" aria-selected=(nav.tab == \"t{t}\") press=pick(\"t{t}\") testId=\"tab-{t}\"\n          text \"T{t}\"").unwrap();
    }
    source.push_str("      button press=add testId=\"add\"\n        text \"Add\"\n      column position=\"relative\" width=320 height=400\n        for tab in nav.tabs.filter(t => shown.includes(t.name)) key=tab.name\n          column position=\"absolute\" inset=0 role=\"tabpanel\" id=`panel-${tab.name}`\n            for entry in tab.stack key=entry.id\n              column navigationKey=`${entry.id}` position=\"absolute\" inset=0\n                text `Panel ${entry.name}` testId=`label-${entry.name}`\n");
    let drawn = Drawn {
        source,
        steps: vec![Step::Tab(1), Step::Press("add"), Step::Tab(0), Step::Tab(2)],
    };
    let run = compare(&drawn).unwrap_or_else(|keys| panic!("refused: {keys:?}"));
    assert!(run.class() < 2, "{:?}", run.other.or(run.summed));
}

/// Five tabs: the first panel holds a field and a list a reply fills, the second `rows`
/// texts, the third `third` texts, the other two one text each; its panels in a container
/// of their own or beside the tablist, or, `nested`, in a container inside a one-item
/// keyed `for`.
fn waiting_plan(rows: usize, third: usize, contained: bool, nested: bool) -> String {
    let mut s = String::from("routes nav\n");
    for t in 0..5 {
        writeln!(s, "  tab t{t} \"{}\"", url(t)).unwrap();
    }
    s.push_str("  notfound\nshape Item\n  id: string\nsource load() as shape Item[]\n  url \"https://tabs.example/items\"\ncomponent App\n  resource items = load() as shape Item[]\n  action pick(name: string)\n    nav = select(nav, name)\n  view\n    main navigationKey=`${top(nav).id}` navigationBack=\"back\" position=\"relative\" width=320 height=480\n      row role=\"tablist\"\n");
    for t in 0..5 {
        writeln!(s, "        button role=\"tab\" aria-controls=\"panel-t{t}\" aria-selected=(nav.tab == \"t{t}\") press=pick(\"t{t}\") testId=\"tab-{t}\"\n          text \"T{t}\"").unwrap();
    }
    let mut indent = "      ".to_owned();
    if nested {
        s.push_str("      for group in [\"g\"] key=group\n");
        indent.push_str("  ");
    }
    if contained || nested {
        writeln!(
            s,
            "{indent}column position=\"relative\" width=320 height=400"
        )
        .unwrap();
        indent.push_str("  ");
    }
    writeln!(s, "{indent}for tab in nav.tabs key=tab.name\n{indent}  column position=\"absolute\" inset=0 role=\"tabpanel\" id=`panel-${{tab.name}}`\n{indent}    for entry in tab.stack key=entry.id\n{indent}      column navigationKey=`${{entry.id}}` position=\"absolute\" inset=0").unwrap();
    let at = format!("{indent}        ");
    writeln!(s, "{at}if entry.name == \"t0\"\n{at}  Draft(name=\"0\")\n{at}  for item in items key=item.id\n{at}    text item.id").unwrap();
    for t in 1..5 {
        writeln!(s, "{at}if entry.name == \"t{t}\"").unwrap();
        let n = match t {
            1 => rows,
            2 => third,
            _ => 1,
        };
        for i in 0..n {
            writeln!(s, "{at}  text \"Row {i} of {t}\"").unwrap();
        }
    }
    s.push_str("component Draft\n  props\n    name: string\n  state draft = \"\"\n  action edit(value: string)\n    draft = value\n  view\n    input aria-label=\"Draft\" value=draft input=edit testId=`field-${name}`\n");
    s
}

/// A step of the counted schedules.
#[derive(Clone, Copy)]
enum Counted {
    Tab(usize),
    Type,
    Reply,
}

/// The work the core counts for the last of `steps` on [`waiting_plan`], `[rows rendered,
/// rows reconciled, bindings run, keys compared, sites projected]`, with the second panel
/// holding 1, 16 and 128 texts.
fn waiting_work(third: usize, contained: bool, steps: &[Counted]) -> Vec<[u64; 5]> {
    work_of(third, contained, false, steps)
}

/// As [`waiting_work`], the panels `nested` in a one-item keyed `for` or not.
fn work_of(third: usize, contained: bool, nested: bool, steps: &[Counted]) -> Vec<[u64; 5]> {
    use contract_difftest::script::Event::{Tap, Type};
    [1, 16, 128]
        .map(|rows| {
            let source = waiting_plan(rows, third, contained, nested);
            let plan = contract::compile(&source).unwrap();
            let engine = CoreEngine::new(&plan, 7, measured()).unwrap();
            let mut core = Host::new(engine, &plan);
            core.engine.open("/").unwrap();
            core.receive().unwrap();
            let caps: Vec<_> = (core.engine.take_work().into_iter())
                .map(|w| w.capability)
                .collect();
            let mut before = core.engine.table_work().unwrap();
            for step in steps {
                before = core.engine.table_work().unwrap();
                match step {
                    Counted::Tab(t) => {
                        case_input(&mut core, &Tap(format!("tab-{t}"))).unwrap();
                    }
                    Counted::Type => {
                        case_input(&mut core, &Type("field-0".into(), "x".into())).unwrap();
                    }
                    Counted::Reply => {
                        let reply = Reply::Response {
                            status: 200,
                            headers: vec![("content-type".into(), "application/json".into())],
                            body: br#"[{"id":"a"},{"id":"b"}]"#.to_vec(),
                        };
                        let cap = caps.last().expect("the list's request");
                        let verdict = core.engine.deliver(cap, reply);
                        assert!(matches!(verdict, Verdict::Accepted), "{verdict:?}");
                        core.engine.run();
                    }
                }
                core.receive().unwrap();
            }
            let after = core.engine.table_work().unwrap();
            [
                after.rows_rendered - before.rows_rendered,
                after.rows_reconciled - before.rows_reconciled,
                after.bindings_run - before.bindings_run,
                after.keys_compared - before.keys_compared,
                after.sites_projected - before.sites_projected,
            ]
        })
        .to_vec()
}

/// While three of five panels wait, a character typed in the first panel and a reply into
/// the list it holds render, run bindings and compare keys as many times whether the
/// second panel, made and left, holds 1, 16 or 128 texts, and render and run as many as
/// once every panel is made: a waiting panel costs a turn nothing unless that turn selects
/// it.
#[test]
fn a_waiting_panel_costs_a_turn_that_does_not_select_it_nothing() {
    let visit = [Counted::Tab(1), Counted::Tab(0)];
    let all = [1, 2, 3, 4, 0].map(Counted::Tab);
    for contained in [true, false] {
        for last in [Counted::Type, Counted::Reply] {
            let steps: Vec<Counted> = visit.iter().copied().chain([last]).collect();
            let work = waiting_work(1, contained, &steps);
            let steps: Vec<Counted> = all.iter().copied().chain([last]).collect();
            let made = waiting_work(1, contained, &steps);
            let counted = |w: &[u64; 5]| [w[0], w[2], w[3]];
            let same = work.iter().all(|w| counted(w) == counted(&work[0]));
            let name = match last {
                Counted::Type => "typed",
                _ => "reply",
            };
            println!("{name} contained={contained}: {work:?}, every panel made: {made:?}");
            assert!(same, "{name} contained={contained}: {work:?}");
            // The made panels' routes are more keyed rows for the publication to inspect.
            let (w, m) = (counted(&work[0]), counted(&made[0]));
            assert!(
                w[..2] == m[..2] && w[2] <= m[2],
                "{name} {contained}: {w:?} {m:?}"
            );
        }
    }
}

/// A first selection makes one panel: its rows, bindings and keys grow with that panel's
/// contents and with nothing else, not with the made panel it neither leaves nor enters.
#[test]
fn a_first_selection_grows_with_the_panel_it_makes_alone() {
    let steps = [Counted::Tab(1), Counted::Tab(0), Counted::Tab(2)];
    for contained in [true, false] {
        let mut by_third = Vec::new();
        for third in [1, 16] {
            let work = waiting_work(third, contained, &steps);
            println!("first selection third={third} contained={contained}: {work:?}");
            let counted = |w: &[u64; 5]| [w[0], w[2], w[3]];
            let same = work.iter().all(|w| counted(w) == counted(&work[0]));
            assert!(same, "third={third} contained={contained}: {work:?}");
            by_third.push(work[0]);
        }
        // A release build counts no work: every reading is zero there.
        if cfg!(debug_assertions) {
            assert!(by_third[1][2] > by_third[0][2], "{by_third:?}");
        }
    }
}

/// A typed character, a reply and a first selection on the nested plan in a native
/// catalogue, with the second panel holding 1, 16 and 128 texts.
const NATIVE_NESTED: [[[u64; 5]; 3]; 3] = [
    [[1, 1, 25, 6, 22], [1, 1, 25, 6, 37], [1, 1, 25, 6, 149]],
    [[1, 1, 29, 10, 24], [1, 1, 29, 10, 39], [1, 1, 29, 10, 151]],
    [[1, 1, 65, 9, 24], [1, 1, 65, 9, 39], [1, 1, 65, 9, 151]],
];

/// The panel list inside a one-item keyed `for`: each tab is still an occurrence of its own,
/// kept inside the group's. A character typed in the first panel, a reply into the list it
/// holds and the first selection of the third tab count the same five readings whether the
/// second panel, made and left, holds 1, 16 or 128 texts. A native catalogue, while its
/// awaited row stands, is held to its recorded readings instead.
#[test]
fn a_nested_panel_list_costs_a_turn_nothing_for_a_panel_it_does_not_touch() {
    let visit = [Counted::Tab(1), Counted::Tab(0)];
    let mut grew = Vec::new();
    let turns = [
        ("typed", Counted::Type),
        ("reply", Counted::Reply),
        ("first selection", Counted::Tab(2)),
    ];
    for ((name, last), recorded) in turns.into_iter().zip(&NATIVE_NESTED) {
        let steps: Vec<Counted> = visit.iter().copied().chain([last]).collect();
        let work = work_of(1, true, true, &steps);
        println!("nested {name}: {work:?}");
        if let Err(moved) = reading(awaited_route(), &work, recorded) {
            grew.push(format!("{name}: {moved}"));
        }
    }
    assert!(grew.is_empty(), "{grew:?}");
}

/// The family's contents carry a height of their own so that a panel's stack of measured
/// texts stays within the layout unit, which keeps the family about selection. One drawn
/// plan with those texts at their intrinsic height shows what that sets aside: it reads the
/// recorded layout difference of a summed column (`layout.difference.intrinsic-column-sum`)
/// and nothing else, every answer, scene property and `Find` agreeing at every step. A
/// tap between the two positions of an edge that column places is of the column's class
/// and is recorded with its edge; one that no such edge explains would be `other`. Its one
/// tabbed scroll the engines' two rules answer unlike is the named difference.
#[test]
fn a_drawn_plan_at_intrinsic_height_reads_the_summed_column_alone() {
    let mut drawn = family().nth(15).unwrap();
    assert!(drawn.source.contains(" height=20 testId"));
    drawn.source = drawn.source.replace(" height=20 testId", " testId");
    let run = compare(&drawn).unwrap_or_else(|keys| panic!("refused: {keys:?}"));
    println!("intrinsic heights: {:?}", run.summed);
    assert_eq!(run.other, None, "{}", drawn.source);
    assert!(run.summed.is_some(), "{}", drawn.source);
    let past: Vec<_> = (run.every.iter())
        .filter(|(_, kind, _)| !matches!(*kind, "summed" | "geometry" | "summed hit" | "unit hit"))
        .filter(|(_, kind, _)| *kind != replies::named::NAMED)
        .collect();
    assert!(past.is_empty(), "{past:?}");
    let named = if cfg!(exact_native) { 0 } else { 1 };
    assert_eq!(run.named(), named, "{:?}", run.every);
}
