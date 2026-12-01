//! A native host's covers and blocks follow the tree: a session that reached a state by edits
//! lays out, covers and publishes as one opened in that state.
use super::*;
use exact_scene::{Snapshot, Tables};

struct Fixed;
impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 20.,
            height: size,
            baseline: size,
        }
    }
}

/// A session and the consumer that applies every revision it publishes.
struct Hosted {
    engine: Interim,
    shown: Snapshot,
}

/// Compile `source` and bind each view's `aria-label` to its tag instead: Contract spells a
/// tag as an element, the wire binds it. A field keeps its label.
fn plan(source: &str) -> Vec<u8> {
    let mut plan = contract::compile(source).unwrap();
    let views: Vec<_> = (plan.nodes.iter())
        .filter(|n| n.node_type == exact_kernel::NodeType::View as u8)
        .flat_map(|n| n.bindings.start..n.bindings.start + n.bindings.len)
        .collect();
    let bindings = plan.bindings.to_mut();
    for at in views {
        let b = &mut bindings[at as usize];
        if b.kind == exact_plan::BindingKind::Prop
            && b.id == exact_kernel::PropId::AccessibilityLabel as u16
        {
            b.id = exact_kernel::PropId::SemanticTag as u16;
        }
    }
    plan.encode()
}

impl Hosted {
    fn open(bytes: &[u8], url: &str) -> Self {
        let engine =
            Interim::from_plan(bytes, 7, Box::new(Fixed), DEFAULT_VIEWPORT, Links::ALL).unwrap();
        let mut hosted = Hosted {
            engine,
            shown: Snapshot::default(),
        };
        hosted.engine.open(url).unwrap();
        hosted.present();
        hosted
    }

    /// Take, apply and acknowledge what the engine publishes.
    fn present(&mut self) {
        if let Some(r) = self.engine.take_revision().unwrap() {
            self.shown.apply(&r).unwrap();
            let h = r.header;
            assert_eq!(
                self.engine
                    .acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
                Verdict::Accepted
            );
        }
    }

    fn find(&mut self, test_id: &str) -> u32 {
        let Ok(Answered::Node(Some(node))) = self.engine.sync(Question::Find {
            test_id: test_id.into(),
        }) else {
            panic!("`{test_id}` must be mounted");
        };
        node
    }

    fn type_into(&mut self, test_id: &str, text: &str) {
        let node = self.find(test_id);
        assert_eq!(
            self.engine.post(Event::Text {
                node,
                text: text.into()
            }),
            Verdict::Queued
        );
        assert_eq!(self.engine.run(), Verdict::Accepted);
        self.present();
    }

    /// What a host was told and what the kernel holds for it, with node ids replaced by
    /// their place in preorder: the page's layout, the bar's rows and the covered rows.
    fn observed(&self) -> Vec<String> {
        let told = self.shown.tables();
        let walked = self.engine.walk().unwrap().unwrap();
        let mut out = describe(&told, self.engine.runner.as_ref().unwrap().kernel());
        if told != walked {
            out.push("the published scene differs from a fresh walk".into());
        }
        out
    }
}

fn describe(t: &Tables, kernel: &exact_kernel::Kernel) -> Vec<String> {
    let place: BTreeMap<u32, usize> = (t.items.iter().enumerate())
        .map(|(i, item)| (item.node.node, i))
        .collect();
    let at = |id: u32| match id {
        0 => "-".to_string(),
        id => place
            .get(&id)
            .map_or_else(|| format!("unshown {id}"), |i| i.to_string()),
    };
    let (mut out, mut rows) = (Vec::new(), Vec::new());
    for (i, item) in t.items.iter().enumerate() {
        let n = item.node;
        let children: Vec<String> = item.children.iter().map(|c| at(*c)).collect();
        let text = t
            .sides
            .texts
            .get(&u64::from(n.node))
            .map(|(_, s)| s.as_str());
        let k = kernel.node(n.node).expect("a shown node is the kernel's");
        let given = (!kernel.host_block_implied(n.node))
            .then(|| kernel.host_block(n.node))
            .flatten();
        out.push(format!(
            "{i} kind={} flags={:#x} frame=({}, {}, {}, {}) children={children:?} text={text:?} tag={:?} cover={:?} block={given:?}",
            n.kind,
            n.flags,
            n.x,
            n.y,
            n.width,
            n.height,
            k.props.str(exact_kernel::PropId::SemanticTag),
            kernel.arena().cover(k.key.index),
        ));
    }
    for (c, title) in t.sides.chrome.values() {
        rows.push(format!(
            "chrome route={} bar={} mode={} large={} scroll={} header={} title={title:?}",
            at(c.node),
            c.bar,
            c.mode,
            c.large,
            at(c.scroll),
            at(c.header)
        ));
    }
    for (c, _) in t.sides.covered.values() {
        rows.push(format!("covered {} whole={}", at(c.node), c.whole));
    }
    for (v, _) in t.sides.viewports.values() {
        rows.push(format!("viewport {} cover={}", at(v.node), v.cover));
    }
    for (e, url) in t.sides.entries.values() {
        rows.push(format!(
            "entry node={} outlet={} order={} presentation={} route={} url={url:?}",
            at(e.node),
            at(e.outlet),
            e.order,
            e.presentation,
            e.route
        ));
    }
    // Rows are kept by node id, which differs between sessions: compare them by content.
    rows.sort();
    out.extend(rows);
    out
}

/// What differs between two observations, by kind: a cover or a host block kept or missing,
/// a frame, a row a host is told.
fn kinds(edited: &[String], fresh: &[String]) -> Vec<&'static str> {
    let field = |line: &str, name: &str| {
        let at = line.find(name).map(|i| &line[i + name.len()..]);
        at.map(|rest| rest.split(" block=").next().unwrap_or(rest).to_string())
    };
    let mut out = Vec::new();
    for (e, f) in edited.iter().zip(fresh) {
        let none = Some("None".to_string());
        for (name, kept, missing) in [
            (" cover=", "cover kept", "cover missing"),
            (" block=", "block kept", "block missing"),
        ] {
            let (e, f) = (field(e, name), field(f, name));
            if e != f && f == none {
                out.push(kept);
            } else if e != f && e == none {
                out.push(missing);
            } else if e != f {
                out.push("cover or block changed");
            }
        }
        if e.split(" text=").next() != f.split(" text=").next() && e.contains(" frame=") {
            out.push("layout");
        }
        if e != f && !e.contains(" frame=") {
            out.push("published row");
        }
    }
    if edited.len() != fresh.len() {
        out.push("node or row count");
    }
    out.sort();
    out.dedup();
    out
}

/// Where two observations first differ, or `None` when they are equal.
fn difference(edited: &[String], fresh: &[String]) -> Option<String> {
    if edited == fresh {
        return None;
    }
    let first = (0..edited.len().max(fresh.len()))
        .find(|&i| edited.get(i) != fresh.get(i))
        .unwrap();
    Some(format!(
        "{:?}; line {first}: edited {:?}, fresh {:?}\nedited:\n{}\nfresh:\n{}",
        kinds(edited, fresh),
        edited.get(first),
        fresh.get(first),
        edited.join("\n"),
        fresh.join("\n")
    ))
}

const BOUND_HEADER: &str = r#"routes nav
  home "/"
component App
  state tag = "TAG"
  action change(value: string)
    tag = value
  view
    view navigationBack="back"
      view navigationKey=`${top(nav).id}`
        view aria-label=tag testId="header"
          text "Title" role="heading" aria-level=1
        input value=tag input=change testId="tag" aria-label="Tag"
"#;

#[test]
fn a_bound_tag_that_stops_being_a_header_gives_the_page_back() {
    let opened = |tag: &str| Hosted::open(&plan(&BOUND_HEADER.replace("TAG", tag)), "/");
    let mut edited = opened("header");
    let covered = edited.observed();
    assert!(
        covered.iter().any(|l| l.starts_with("covered ")),
        "the header is covered when the session opens:\n{}",
        covered.join("\n")
    );
    edited.type_into("tag", "section");
    let fresh = opened("section");
    if let Some(d) = difference(&edited.observed(), &fresh.observed()) {
        panic!("a session edited to `section` differs from one opened there: {d}");
    }
}

/// Every state a cover or a host block reads, as an app's state and its location. A session
/// opened with it is the reference the edited one is judged against.
#[derive(Clone, Debug, PartialEq)]
struct State {
    /// The tag of the home route's header, its first child unless another stands first.
    tag: &'static str,
    /// The tag of a node inserted as the route's first child (`none`: not there).
    lead: &'static str,
    /// The header replaced by another header, a different node.
    swap: bool,
    /// The covered header's heading.
    title: &'static str,
    /// The tag of a node deeper in the page, never a route's first child: a `dialog` there is
    /// blocked, a `header` is not covered.
    deep: &'static str,
    /// A keyed list standing first in the route: `none`, header first, or header second.
    order: &'static str,
    /// The tag of the pushed route's first child.
    detail: &'static str,
    /// What the home route says of its bar (`navigationBar`): `auto` and `transparent` show
    /// it, and `none` says the route has none, so its header is on the page as written and
    /// the scroll the route names starts under it.
    bar: &'static str,
    /// The outlet's `viewport-fit` is `cover`: the page is the whole window.
    fit: bool,
    /// Where the stack stands.
    at: At,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    Home,
    /// Pushed over home, which stays mounted under it.
    Detail,
    /// A route gone to, not pushed: the stack keeps home under it.
    Other,
}

const START: State = State {
    tag: "header",
    lead: "none",
    swap: false,
    title: "Home",
    deep: "section",
    order: "none",
    detail: "header",
    bar: "auto",
    fit: false,
    at: At::Home,
};

/// The tags a native host covers (`header`, a route's first child) or blocks (`dialog`), a
/// site's `nav`, and one it reads nothing of.
const TAGS: [&str; 4] = ["header", "section", "dialog", "nav"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Edit {
    Tag(&'static str),
    Lead(&'static str),
    Swap(bool),
    Title(&'static str),
    Deep(&'static str),
    Order(&'static str),
    Detail(&'static str),
    Bar(&'static str),
    Fit(bool),
    Push,
    Back,
    Other,
    Home,
}

impl Edit {
    fn all() -> Vec<Edit> {
        let mut all: Vec<Edit> = TAGS.iter().map(|t| Edit::Tag(t)).collect();
        all.extend(["none", "section", "header"].map(Edit::Lead));
        all.extend([true, false].map(Edit::Swap));
        all.extend(["Home", "Start"].map(Edit::Title));
        all.extend(["header", "section", "dialog"].map(Edit::Deep));
        all.extend(["none", "first", "second"].map(Edit::Order));
        all.extend(["header", "section"].map(Edit::Detail));
        all.extend(["auto", "transparent", "none"].map(Edit::Bar));
        all.extend([true, false].map(Edit::Fit));
        all.extend([Edit::Push, Edit::Back, Edit::Other, Edit::Home]);
        all
    }

    /// The button that makes the edit.
    fn button(self) -> String {
        match self {
            Edit::Tag(v) => format!("tag-{v}"),
            Edit::Lead(v) => format!("lead-{v}"),
            Edit::Swap(v) => format!("swap-{v}"),
            Edit::Title(v) => format!("title-{v}"),
            Edit::Deep(v) => format!("deep-{v}"),
            Edit::Order(v) => format!("order-{v}"),
            Edit::Detail(v) => format!("detail-{v}"),
            Edit::Bar(v) => format!("bar-{v}"),
            Edit::Fit(v) => format!("fit-{v}"),
            Edit::Push => "push".into(),
            Edit::Back => "back".into(),
            Edit::Other => "other".into(),
            Edit::Home => "home".into(),
        }
    }

    /// What the edit changes, as a report names it.
    fn kind(self) -> &'static str {
        match self {
            Edit::Tag(_) => "first child's tag",
            Edit::Lead(_) => "first child inserted or removed",
            Edit::Swap(_) => "first child replaced",
            Edit::Title(_) => "covered title's text",
            Edit::Deep(_) => "deeper header or dialog",
            Edit::Order(_) => "keyed list first",
            Edit::Detail(_) => "pushed route's tag",
            Edit::Bar(_) => "route's bar said or unsaid",
            Edit::Fit(_) => "viewport's fit",
            Edit::Push | Edit::Back => "route kept under a push",
            Edit::Other | Edit::Home => "route recreated",
        }
    }

    /// The state after the edit, or `None` where it changes nothing or the stack cannot
    /// make it.
    fn apply(self, s: &State) -> Option<State> {
        let mut n = s.clone();
        match self {
            Edit::Tag(v) => n.tag = v,
            Edit::Lead(v) => n.lead = v,
            Edit::Swap(v) => n.swap = v,
            Edit::Title(v) => n.title = v,
            Edit::Deep(v) => n.deep = v,
            Edit::Order(v) => n.order = v,
            Edit::Detail(v) => n.detail = v,
            Edit::Bar(v) => n.bar = v,
            Edit::Fit(v) => n.fit = v,
            Edit::Push if s.at == At::Home => n.at = At::Detail,
            Edit::Back if s.at == At::Detail => n.at = At::Home,
            Edit::Other if s.at == At::Home => n.at = At::Other,
            Edit::Home if s.at == At::Other => n.at = At::Home,
            Edit::Push | Edit::Back | Edit::Other | Edit::Home => return None,
        }
        (n != *s).then_some(n)
    }
}

const STACK: &str = r#"shape Window
  width: number
routes nav
  home "/"
    detail "/detail"
  other "/other"
component App
  resource viewport = exactViewport() as shape Window
  state broken = false
  state tag = "{tag}"
  state lead = "{lead}"
  state swap = {swap}
  state title = "{title}"
  state deep = "{deep}"
  state order = "{order}"
  state detail = "{detail}"
  state bar = "{bar}"
  state fit = {fit}
  action setTag(v: string)
    tag = v
  action setLead(v: string)
    lead = v
  action setSwap(v: bool)
    swap = v
  action setTitle(v: string)
    title = v
  action setDeep(v: string)
    deep = v
  action setOrder(v: string)
    order = v
  action setDetail(v: string)
    detail = v
  action setBar(v: string)
    bar = v
  action setFit(v: bool)
    fit = v
  action push
    nav = push(nav, path("detail"))
  action back
    nav = back(nav)
  action other
    nav = go(nav, "/other")
  action home
    nav = go(nav, "/")
  action breakTurn
    broken = true
  action breakRoute
    nav = push(nav, path("detail"))
    broken = true
  view
    column navigationBack="back" aria-label=(viewport.width == 500 ? "dialog" : "section") viewport-fit=(fit ? "cover" : "auto")
      for visit in stack(nav) key=visit.id
        if visit.name == "home"
          column navigationKey=`${visit.id}` navigationBar=bar navigationScroll="body"
            if lead != "none"
              view aria-label=lead
                text "Lead" role="heading" aria-level=2
            if order != "none"
              for row in (order == "first" ? ["header", "section"] : ["section", "header"]) key=row
                view aria-label=row testId=`row-${row}`
                  text row role="heading" aria-level=2
            if swap
              view aria-label="header"
                text "Swapped" role="heading" aria-level=1
            else
              view aria-label=(viewport.width == 500 ? "section" : tag)
                text title role="heading" aria-level=1
            view
              view aria-label=deep
                text "Deep" role="heading" aria-level=2
            scroll id="body" height=17
              text "Body"
        if visit.name == "detail"
          column navigationKey=`${visit.id}`
            view aria-label=detail
              text "Detail" role="heading" aria-level=1
            text "Detail body"
        if visit.name == "other"
          column navigationKey=`${visit.id}`
            view aria-label="header"
              text "Other" role="heading" aria-level=1
            text "Other body"
      column
        for i in range(broken ? -1 : 0) key=i
          text "Never"
        button "break-turn" press=breakTurn testId="break-turn"
        button "break-route" press=breakRoute testId="break-route"
BUTTONS"#;

fn source(s: &State) -> String {
    let press = |e: Edit| {
        let call = match e {
            Edit::Tag(v) => format!("setTag(\"{v}\")"),
            Edit::Lead(v) => format!("setLead(\"{v}\")"),
            Edit::Swap(v) => format!("setSwap({v})"),
            Edit::Title(v) => format!("setTitle(\"{v}\")"),
            Edit::Deep(v) => format!("setDeep(\"{v}\")"),
            Edit::Order(v) => format!("setOrder(\"{v}\")"),
            Edit::Detail(v) => format!("setDetail(\"{v}\")"),
            Edit::Bar(v) => format!("setBar(\"{v}\")"),
            Edit::Fit(v) => format!("setFit({v})"),
            Edit::Push => "push".into(),
            Edit::Back => "back".into(),
            Edit::Other => "other".into(),
            Edit::Home => "home".into(),
        };
        format!(
            "        button \"{0}\" press={call} testId=\"{0}\"\n",
            e.button()
        )
    };
    STACK
        .replace("{tag}", s.tag)
        .replace("{lead}", s.lead)
        .replace("{swap}", &s.swap.to_string())
        .replace("{title}", s.title)
        .replace("{deep}", s.deep)
        .replace("{order}", s.order)
        .replace("{detail}", s.detail)
        .replace("{bar}", s.bar)
        .replace("{fit}", &s.fit.to_string())
        .replace(
            "BUTTONS",
            &Edit::all().into_iter().map(press).collect::<String>(),
        )
}

fn url(at: At) -> &'static str {
    match at {
        At::Home => "/",
        At::Detail => "/detail",
        At::Other => "/other",
    }
}

impl Hosted {
    fn press(&mut self, test_id: &str) -> Verdict {
        let node = self.find(test_id);
        assert_eq!(self.engine.post(Event::Press { node }), Verdict::Queued);
        let verdict = self.engine.run();
        self.present();
        verdict
    }
}

/// Observations of sessions opened in a state, by state.
type Fresh = BTreeMap<String, Vec<String>>;

/// Run `edits` from `START` with `seed` armed after the open, and judge the session after
/// each edit against one opened in the state it reached: the first edit after which they
/// differ, and how.
fn judge(
    start: &[u8],
    edits: &[Edit],
    seed: native::CoverSeed,
    fresh: &mut Fresh,
) -> Option<(usize, String)> {
    let mut edited = Hosted::open(start, "/");
    edited.engine.native_given.seed = seed;
    // The seed is the native pass's own handling of a refused resize, which the runner's check
    // of a commit's tree otherwise refuses first.
    if seed == native::CoverSeed::KeepTree {
        (edited.engine.runner.as_mut().unwrap()).set_tree_check(None);
    }
    let mut state = START;
    let opened = fresh.entry(format!("{state:?}")).or_insert_with(|| {
        let opened = Hosted::open(start, "/").observed();
        designed(&state, &opened);
        opened
    });
    if let Some(d) = refused(&mut edited, opened) {
        return Some((0, d));
    }
    for (i, edit) in edits.iter().enumerate() {
        state = edit
            .apply(&state)
            .expect("a generated edit changes the state");
        let verdict = edited.press(&edit.button());
        if verdict != Verdict::Accepted {
            return Some((i, format!("{edit:?} was {verdict:?}")));
        }
        let expected = fresh.entry(format!("{state:?}")).or_insert_with(|| {
            let opened = Hosted::open(&plan(&source(&state)), url(state.at)).observed();
            designed(&state, &opened);
            opened
        });
        if let Some(d) = difference(&edited.observed(), expected) {
            return Some((i, d));
        }
        if let Some(d) = refused(&mut edited, expected) {
            return Some((i, d));
        }
    }
    None
}

/// What the design says of `s`, asserted of `seen`, a session opened in it: the title each
/// mounted route's bar shows (a route's first child that is a `header` around one heading
/// gives it; nothing else does), each page's height, the covered rows, one a title, and each
/// covered header's height, none. A mistake the edited and the opened session share is found here.
fn designed(s: &State, seen: &[String]) {
    let home = if s.bar == "none" {
        // A route that says it has no bar: its header is the page's, as written.
        None
    } else if s.lead != "none" {
        (s.lead == "header").then_some("Lead")
    } else if s.order != "none" {
        (s.order == "first").then_some("header")
    } else if s.swap {
        Some("Swapped")
    } else {
        (s.tag == "header").then_some(s.title)
    };
    let routes = match s.at {
        At::Home => vec![home],
        At::Detail => vec![home, (s.detail == "header").then_some("Detail")],
        At::Other => vec![home, Some("Other")],
    };
    let mut want: Vec<String> = (routes.iter())
        .map(|t| format!("{:?}", t.unwrap_or("")))
        .collect();
    want.sort();
    let mut got = titles(seen);
    got.sort();
    let all = seen.join("\n");
    assert_eq!(got, want, "the bar's titles in {s:?}:\n{all}");
    // Each page is as tall as the lines it lays out, each its size (a level-one heading 28, a
    // level-two 22, body text 17); a covered header and a `dialog`, the top layer's, lay out
    // none.
    let (h1, h2, body) = (28., 22., 17.);
    let shown = |b: bool| if b { 1. } else { 0. };
    let first = if s.lead != "none" || s.order != "none" {
        h2
    } else {
        h1
    };
    let mut pages = vec![
        shown(s.lead != "none") * h2
            + shown(s.order != "none") * 2. * h2
            + shown(s.swap || s.tag != "dialog") * h1
            + shown(s.deep != "dialog") * h2
            + body
            - shown(home.is_some()) * first,
    ];
    // The scroll the home route names is its last line and starts under every line above it:
    // under its header too where the route says it has no bar, the header being the page's.
    let named: Vec<f32> = (lines(seen, "chrome ").into_iter())
        .filter_map(|row| row.split(" scroll=").nth(1)?.split(' ').next())
        .filter_map(|at| seen.iter().find(|l| l.split(' ').next() == Some(at)))
        .filter_map(|l| l.split(" frame=(").nth(1)?.split(", ").nth(1)?.parse().ok())
        .collect();
    assert_eq!(
        named,
        [pages[0] - body],
        "where the named scroll starts in {s:?}:\n{all}"
    );
    match s.at {
        At::Home => {}
        At::Detail => pages.push(h1 + body - shown(s.detail == "header") * h1),
        At::Other => pages.push(body),
    }
    let mut heights: Vec<f32> = (lines(seen, "chrome ").into_iter())
        .map(|row| {
            let route = row
                .split(" route=")
                .nth(1)
                .and_then(|r| r.split(' ').next());
            let item = (seen.iter()).find(|l| l.split(' ').next() == route);
            let frame = item
                .and_then(|l| l.split(" frame=(").nth(1))
                .unwrap_or_default();
            let height = frame.split(')').next().and_then(|f| f.split(", ").nth(3));
            height.and_then(|h| h.parse().ok()).unwrap_or(f32::NAN)
        })
        .collect();
    pages.sort_by(f32::total_cmp);
    heights.sort_by(f32::total_cmp);
    assert_eq!(heights, pages, "the pages' heights in {s:?}:\n{all}");
    let covered = routes.iter().flatten().count();
    assert_eq!(
        lines(seen, "covered ").len(),
        covered,
        "covered rows in {s:?}:\n{all}"
    );
    let whole: Vec<&String> = (seen.iter())
        .filter(|l| l.contains(" cover=Some(Whole)"))
        .collect();
    assert_eq!(whole.len(), covered, "covered headers in {s:?}:\n{all}");
    for line in whole {
        assert!(
            line.contains("tag=Some(\"header\")") && line.contains(", 0) children="),
            "a covered header has no height in {s:?}: {line}"
        );
    }
}

/// Each step the session refuses, taken where it stands: a resize whose tree the native pass
/// refuses (the root a `dialog`, the header a `section`), and a turn and a route whose commit
/// the runner refuses. After each the session is as it was, judged against `opened`, one
/// opened in its state.
fn refused(edited: &mut Hosted, opened: &[String]) -> Option<String> {
    let wide = Viewport {
        width: 500.,
        ..DEFAULT_VIEWPORT
    };
    for step in ["resize", "break-turn", "break-route"] {
        let verdict = match step {
            "resize" => edited.engine.resize(wide),
            press => edited.press(press),
        };
        if !matches!(verdict, Verdict::AppRefused | Verdict::CommitRefused) {
            return Some(format!("the refused {step} was {verdict:?}"));
        }
        if let Some(d) = difference(&edited.observed(), opened) {
            return Some(format!("after the refused {step}: {d}"));
        }
        edited.present();
        if let Some(d) = difference(&edited.observed(), opened) {
            return Some(format!("published after the refused {step}: {d}"));
        }
    }
    None
}

/// The edits that can follow `state`, each with the state it makes.
fn next(state: &State) -> Vec<(Edit, State)> {
    (Edit::all().into_iter())
        .filter_map(|e| e.apply(state).map(|n| (e, n)))
        .collect()
}

/// Sequences of edits from `START`: every one of up to two edits, then `random` more of three
/// to six, drawn from a fixed generator.
fn sequences(random: usize) -> Vec<Vec<Edit>> {
    let mut out: Vec<Vec<Edit>> = Vec::new();
    for (a, s) in next(&START) {
        out.push(vec![a]);
        for (b, _) in next(&s) {
            out.push(vec![a, b]);
        }
    }
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut draw = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    };
    for _ in 0..random {
        let (mut state, mut edits) = (START, Vec::new());
        for _ in 0..3 + draw(4) {
            let options = next(&state);
            let (e, n) = options[draw(options.len())].clone();
            edits.push(e);
            state = n;
        }
        out.push(edits);
    }
    out
}

/// Each failing sequence by the kind of the edit after which it first differs: the kind,
/// how many sequences, the shortest prefix that fails, and its difference.
fn explore(random: usize, seed: native::CoverSeed) -> Vec<(String, usize, Vec<Edit>, String)> {
    let start = plan(&source(&START));
    let mut fresh = Fresh::new();
    let mut found: BTreeMap<&str, (usize, Vec<Edit>, String)> = BTreeMap::new();
    for edits in sequences(random) {
        let Some((at, difference)) = judge(&start, &edits, seed, &mut fresh) else {
            continue;
        };
        let prefix = edits[..=at].to_vec();
        let entry = (found.entry(edits[at].kind()))
            .or_insert_with(|| (0, prefix.clone(), difference.clone()));
        entry.0 += 1;
        if prefix.len() < entry.1.len() {
            (entry.1, entry.2) = (prefix, difference);
        }
    }
    (found.into_iter())
        .map(|(kind, (count, edits, difference))| (kind.to_string(), count, edits, difference))
        .collect()
}

fn report(found: &[(String, usize, Vec<Edit>, String)]) -> String {
    (found.iter())
        .map(|(kinds, count, edits, difference)| {
            let first = difference.lines().next().unwrap_or_default();
            format!("{kinds}: {count} sequences, shortest {edits:?}\n  {first}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn every_edit_a_cover_reads_leaves_the_session_as_one_opened_after_it() {
    let found = explore(120, native::CoverSeed::None);
    assert!(found.is_empty(), "{}", report(&found));
}

#[test]
fn keeping_a_cover_the_tree_no_longer_asks_for_is_refused() {
    let found = explore(0, native::CoverSeed::KeepStale);
    assert!(!found.is_empty(), "the seed went unnoticed");
    println!("{}", report(&found));
}

/// A route that comes to say it has no bar gives its header back to the page, and the scroll
/// it names moves down under it: a cover kept then is found at that edit, as a cover kept
/// and a layout that differs from a session opened there.
#[test]
fn keeping_the_cover_of_a_route_that_says_it_has_no_bar_is_refused() {
    let found = explore(0, native::CoverSeed::KeepStale);
    let said = Edit::Bar("none");
    let Some((_, _, edits, difference)) = found.iter().find(|(kind, ..)| kind == said.kind())
    else {
        panic!(
            "the seed went unnoticed where a route says it has no bar:\n{}",
            report(&found)
        );
    };
    assert_eq!(edits, &[said], "{difference}");
    let first = difference.lines().next().unwrap_or_default();
    assert!(
        first.contains("\"cover kept\"") && first.contains("\"layout\""),
        "{first}"
    );
}

#[test]
fn skipping_a_cover_the_tree_asks_for_is_refused() {
    let found = explore(0, native::CoverSeed::SkipNew);
    assert!(!found.is_empty(), "the seed went unnoticed");
    println!("{}", report(&found));
}

#[test]
fn keeping_the_tree_of_a_refused_resize_is_refused() {
    let found = explore(0, native::CoverSeed::KeepTree);
    assert!(!found.is_empty(), "the seed went unnoticed");
    println!("{}", report(&found));
}

/// A `dialog` laid out in the viewport's block keeps its frame when a box before it grows, and
/// its place from its moved parent is published again.
#[test]
fn a_blocked_dialog_whose_parent_moves_is_told_its_new_place() {
    let source = |grow: bool| {
        format!(
            r#"component App
  state grow = {grow}
  action more
    grow = true
  view
    column
      if grow
        text "Grow"
      view
        view aria-label="dialog"
          text "Deep"
      button "more" press=more testId="more"
"#
        )
    };
    let mut edited = Hosted::open(&plan(&source(false)), "/");
    assert_eq!(edited.press("more"), Verdict::Accepted);
    let fresh = Hosted::open(&plan(&source(true)), "/");
    if let Some(d) = difference(&edited.observed(), &fresh.observed()) {
        panic!("a dialog moved by a sibling differs from one opened there: {d}");
    }
}

/// A page of `rows` text rows, a field nothing covers and `dialogs` dialogs, under a covered
/// route header when `route`.
#[cfg(debug_assertions)]
fn page(rows: usize, dialogs: usize, route: bool) -> Hosted {
    let (routes, open, at) = match route {
        true => (
            "routes nav\n  home \"/\"\n",
            "    view navigationBack=\"back\"\n      view navigationKey=`${top(nav).id}`\n        view aria-label=\"header\"\n          text \"Title\" role=\"heading\" aria-level=1\n",
            "        ",
        ),
        false => ("", "    view\n", "      "),
    };
    let source = format!(
        r#"{routes}component App
  state draft = ""
  action edit(value: string)
    draft = value
  view
{open}{at}input value=draft input=edit testId="field" aria-label="Draft"
{at}for row in range({rows}) key=row
{at}  text `${{row}}`
{at}for d in range({dialogs}) key=d
{at}  view aria-label="dialog"
{at}    text `${{d}}`
"#
    );
    Hosted::open(&plan(&source), "/")
}

/// What an edit no cover reads costs, with `seed` armed: the native passes it makes, the
/// nodes on the page, and the work the passes count (each node a discovery walk visits, each
/// probe for a row of the record).
#[cfg(debug_assertions)]
fn edit_cost(page: &mut Hosted, seed: native::CoverSeed) -> (usize, usize, usize) {
    page.engine.native_given.seed = seed;
    let _ = page.engine.take_scroll_work();
    let before = page.engine.native_given.work;
    page.type_into("field", "x");
    let passes = page.engine.take_scroll_work()[4];
    let work = page.engine.native_given.work - before;
    let k = page.engine.runner.as_ref().unwrap().kernel();
    let (mut stack, mut nodes) = (k.roots(), 0);
    while let Some(id) = stack.pop() {
        nodes += 1;
        stack.extend(k.node(id).unwrap().children());
    }
    assert!(passes > 0);
    (passes, nodes, work)
}

/// The work of an edit on a page of no route, popover or `dialog`, at three sizes.
#[cfg(debug_assertions)]
fn bare(seed: native::CoverSeed) -> Vec<usize> {
    let mut work = vec![];
    for rows in [8, 64, 512] {
        let (passes, nodes, done) = edit_cost(&mut page(rows, 0, false), seed);
        println!("{rows} rows, {seed:?}: {passes} passes, {nodes} nodes, work {done}");
        work.push(done);
    }
    work
}

/// A page with nothing to cover or block is not walked: an edit costs no work at 8, 64 or 512
/// rows.
#[cfg(debug_assertions)]
#[test]
fn a_page_with_nothing_to_cover_or_block_is_not_walked() {
    assert_eq!(bare(native::CoverSeed::None), [0, 0, 0]);
}

#[cfg(debug_assertions)]
#[test]
fn walking_a_page_with_nothing_to_cover_or_block_is_refused() {
    assert_ne!(
        bare(native::CoverSeed::WalkAlways),
        [0, 0, 0],
        "the seed went unnoticed"
    );
}

/// The work of an edit on a page of 64 rows under a covered header with `n` dialogs, against
/// the law: each pass visits each node once and probes once for each of the record's rows,
/// its cover and its `n` blocks.
#[cfg(debug_assertions)]
fn dialogs(seed: native::CoverSeed) -> Vec<(usize, usize)> {
    let mut out = vec![];
    for n in [4, 16, 64] {
        let mut page = page(64, n, true);
        let record = &page.engine.native_given;
        assert_eq!((record.covers.len(), record.blocks.len()), (1, n));
        let (passes, nodes, work) = edit_cost(&mut page, seed);
        println!("{n} dialogs, {seed:?}: {passes} passes, {nodes} nodes, work {work}");
        out.push((work, passes * (nodes + 1 + n)));
    }
    out
}

#[cfg(debug_assertions)]
#[test]
fn a_pass_walks_the_page_once_and_probes_each_row_of_its_record_once() {
    for (work, law) in dialogs(native::CoverSeed::None) {
        assert_eq!(work, law);
    }
}

#[cfg(debug_assertions)]
#[test]
fn taking_covers_back_by_walking_the_page_is_refused() {
    let seen = dialogs(native::CoverSeed::Rescan);
    assert!(
        seen.iter().any(|(work, law)| work != law),
        "the seed went unnoticed"
    );
}

#[cfg(debug_assertions)]
#[test]
fn scanning_the_ask_for_each_row_of_the_record_is_refused() {
    let seen = dialogs(native::CoverSeed::Scan);
    assert!(
        seen.iter().any(|(work, law)| work != law),
        "the seed went unnoticed"
    );
}

/// The lines of an observation that start with `prefix`.
fn lines<'a>(observed: &'a [String], prefix: &str) -> Vec<&'a str> {
    (observed.iter())
        .filter(|l| l.starts_with(prefix))
        .map(String::as_str)
        .collect()
}

/// Each shown node's frame, in preorder.
fn frames(observed: &[String]) -> Vec<&str> {
    (observed.iter())
        .filter_map(|l| l.split(" frame=").nth(1))
        .map(|rest| rest.split(" children=").next().unwrap_or(rest))
        .collect()
}

/// The titles the bar is given, one a route.
fn titles(observed: &[String]) -> Vec<&str> {
    (lines(observed, "chrome "))
        .into_iter()
        .filter_map(|l| l.split(" title=").nth(1))
        .collect()
}

impl Hosted {
    /// Whether the kernel holds a cover and a given block for the node `test_id` names.
    fn grants(&mut self, test_id: &str) -> (bool, bool) {
        let id = self.find(test_id);
        let k = self.engine.runner.as_ref().unwrap().kernel();
        let n = k.node(id).unwrap();
        let block = !k.host_block_implied(id) && k.host_block(id).is_some();
        (k.arena().cover(n.key.index).is_some(), block)
    }

    /// A native pass with nothing changed: a resize to the viewport the session has.
    fn pass_again(&mut self) {
        let viewport = self.engine.viewport;
        assert_eq!(self.engine.resize(viewport), Verdict::Accepted);
        self.present();
    }
}

/// A root with a navigation key and no separately keyed screen is no route: a `header` first
/// in it stays on the page with its title, and nothing is covered.
#[test]
fn a_keyed_root_alone_keeps_its_header_on_the_page() {
    let source = |tag: &str| {
        format!(
            r#"component App
  state tag = "{tag}"
  action change(value: string)
    tag = value
  view
    view navigationKey="home"
      view aria-label=tag
        text "Title" role="heading" aria-level=1
      input value=tag input=change testId="tag" aria-label="Tag"
      text "Body"
"#
        )
    };
    let section = Hosted::open(&plan(&source("section")), "/").observed();
    for mut page in [Hosted::open(&plan(&source("header")), "/"), {
        let mut edited = Hosted::open(&plan(&source("section")), "/");
        edited.type_into("tag", "header");
        edited
    }] {
        let header = page.observed();
        let all = header.join("\n");
        assert_eq!(frames(&header), frames(&section), "the page:\n{all}");
        assert!(lines(&header, "covered ").is_empty(), "{all}");
        assert!(titles(&header).iter().all(|t| *t == "\"\""), "{all}");
        page.pass_again();
        assert_eq!(page.observed(), header, "a second pass changes nothing");
    }
}

/// An alert popover first in a route is the top layer's, never the bar: switched to `header`
/// it keeps its block, gets no cover, and gives the bar no title.
#[test]
fn an_alert_popover_first_in_a_route_is_never_the_bar() {
    let source = |tag: &str| {
        format!(
            r#"routes nav
  home "/"
component App
  state tag = "{tag}"
  action change(value: string)
    tag = value
  action show
    showModal("alert")
  view
    view navigationBack="back"
      view navigationKey=`${{top(nav).id}}`
        column aria-label=tag id="alert" role="alertdialog" popover="manual" testId="alert"
          text "Alert" role="heading" aria-level=1
          text "Continue?"
          button popovertarget="alert" popovertargetaction="hide"
            text "OK"
        input value=tag input=change testId="tag" aria-label="Tag"
        button press=show
          text "Open"
"#
        )
    };
    let opened = |tag: &str| {
        let mut engine = Interim::from_plan(
            &plan(&source(tag)),
            7,
            Box::new(Fixed),
            DEFAULT_VIEWPORT,
            Links::ALL,
        )
        .unwrap();
        assert!(engine.select_dialog_commands().unwrap());
        let mut hosted = Hosted {
            engine,
            shown: Snapshot::default(),
        };
        hosted.engine.open("/").unwrap();
        hosted.present();
        hosted
    };
    let fresh = opened("header");
    let mut edited = opened("section");
    edited.type_into("tag", "header");
    for mut page in [fresh, edited] {
        let seen = page.observed();
        let all = seen.join("\n");
        assert_eq!(page.grants("alert"), (false, true), "cover, block:\n{all}");
        assert!(lines(&seen, "covered ").is_empty(), "{all}");
        assert!(titles(&seen).iter().all(|t| *t == "\"\""), "{all}");
    }
}
/// A header the page does not show gives the bar nothing: no title and no cover. Its box keeps
/// its place on the page, unseen, as on the web.
#[test]
fn a_hidden_header_gives_the_bar_nothing() {
    let source = |tag: &str, shown: &str| {
        format!(
            r#"routes nav
  home "/"
component App
  state shown = "{shown}"
  action change(value: string)
    shown = value
  view
    view navigationBack="back"
      view navigationKey=`${{top(nav).id}}`
        {tag} visibility=shown testId="header"
          text "Title" role="heading" aria-level=1
        input value=shown input=change testId="shown" aria-label="Shown"
"#
        )
    };
    let visible = Hosted::open(&plan(&source("header", "visible")), "/").observed();
    // The page with no header there: what a hidden header leaves of the page.
    let section = Hosted::open(&plan(&source("section", "hidden")), "/").observed();
    assert_eq!(titles(&visible), ["\"Title\""], "{}", visible.join("\n"));
    let fresh = Hosted::open(&plan(&source("header", "hidden")), "/");
    let mut edited = Hosted::open(&plan(&source("header", "visible")), "/");
    edited.type_into("shown", "hidden");
    for mut page in [fresh, edited] {
        let seen = page.observed();
        let all = seen.join("\n");
        assert_eq!(frames(&seen), frames(&section), "the page:\n{all}");
        assert!(lines(&seen, "covered ").is_empty(), "{all}");
        assert!(titles(&seen).iter().all(|t| *t == "\"\""), "{all}");
        assert_eq!(
            page.grants("header"),
            (false, false),
            "cover, block:\n{all}"
        );
    }
}

impl Hosted {
    fn open_at(bytes: &[u8], url: &str, viewport: Viewport) -> Self {
        let engine = Interim::from_plan(bytes, 7, Box::new(Fixed), viewport, Links::ALL).unwrap();
        let mut hosted = Hosted {
            engine,
            shown: Snapshot::default(),
        };
        hosted.engine.open(url).unwrap();
        hosted.present();
        hosted
    }
}

/// At width 500 the route's header becomes a `section` and the app's root a `dialog`, whose
/// block a root cannot be given: the resize is refused.
const RESIZED: &str = r#"shape Window
  width: number
routes nav
  home "/"
component App
  resource viewport = exactViewport() as shape Window
  view
    view navigationBack="back" aria-label=(viewport.width == 500 ? "dialog" : "section")
      view navigationKey=`${top(nav).id}`
        view aria-label=(viewport.width == 500 ? "section" : "header")
          text "Title" role="heading" aria-level=1
        text "Body"
"#;

#[test]
fn a_refused_resize_keeps_the_cover_the_record_and_the_tree() {
    let narrow = Viewport {
        width: 320.,
        ..DEFAULT_VIEWPORT
    };
    let mut page = Hosted::open_at(&plan(RESIZED), "/", narrow);
    let before = page.observed();
    assert_eq!(lines(&before, "covered ").len(), 1, "{}", before.join("\n"));
    assert_eq!(titles(&before), ["\"Title\""], "{}", before.join("\n"));
    let wide = Viewport {
        width: 500.,
        ..DEFAULT_VIEWPORT
    };
    assert_eq!(page.engine.resize(wide), Verdict::AppRefused);
    if let Some(d) = difference(&page.observed(), &before) {
        panic!("a refused resize left the session changed: {d}");
    }
    page.present();
    if let Some(d) = difference(&page.observed(), &before) {
        panic!("a publication after a refused resize changed the session: {d}");
    }
    // The next pass takes back what the record says it gave, and no more.
    page.pass_again();
    if let Some(d) = difference(&page.observed(), &before) {
        panic!("the pass after a refused resize changed the session: {d}");
    }
}

/// A turn makes the app's root a `dialog`, whose block a root cannot be given, and the route's
/// header a `section`; another turns both back.
const WIDENED: &str = r#"routes nav
  home "/"
component App
  state wide = false
  action widen
    wide = true
  action narrow
    wide = false
  view
    view navigationBack="back" aria-label=(wide ? "dialog" : "section")
      view navigationKey=`${top(nav).id}`
        view aria-label=(wide ? "section" : "header") testId="header"
          text "Title" role="heading" aria-level=1
        button "widen" press=widen testId="widen"
        button "narrow" press=narrow testId="narrow"
"#;

/// A turn whose tree the native pass would refuse is refused inside the runner's commit, and
/// the session is as it opened.
#[test]
fn a_turn_whose_tree_the_pass_refuses_is_refused() {
    let mut page = Hosted::open(&plan(WIDENED), "/");
    let before = page.observed();
    let widen = page.find("widen");
    assert_eq!(
        page.engine.post(Event::Press { node: widen }),
        Verdict::Queued
    );
    assert_ne!(page.engine.run(), Verdict::Accepted, "the turn is refused");
    if let Some(d) = difference(&page.observed(), &before) {
        panic!("a refused turn changed the session: {d}");
    }
}

/// Publish after a turn whose tree the native pass refuses, the runner's check of a commit's
/// tree removed and `seed` armed: what the kernel then holds for the header, and the record's
/// covers and blocks. A turn back is published as the session opened.
fn refused_publication(seed: native::CoverSeed) -> ((bool, bool), [usize; 2]) {
    let mut page = Hosted::open(&plan(WIDENED), "/");
    let before = page.observed();
    (page.engine.runner.as_mut().unwrap()).set_tree_check(None);
    page.engine.native_given.seed = seed;
    let widen = page.find("widen");
    assert_eq!(
        page.engine.post(Event::Press { node: widen }),
        Verdict::Queued
    );
    assert_eq!(page.engine.run(), Verdict::Accepted);
    assert!(
        page.engine.take_revision().is_err(),
        "the pass refuses a root's block"
    );
    let held = page.grants("header");
    let given = &page.engine.native_given;
    let record = [given.covers.len(), given.blocks.len()];
    assert_eq!(page.press("narrow"), Verdict::Accepted);
    if let Some(d) = difference(&page.observed(), &before) {
        panic!("a turn back after a refused publication differs from the open: {d}");
    }
    (held, record)
}

/// A pass the kernel refuses changes neither the kernel's covers and blocks nor its record:
/// the header keeps its cover, and the record its one cover and no block.
#[test]
fn a_refused_pass_changes_no_cover_and_no_record() {
    assert_eq!(
        refused_publication(native::CoverSeed::None),
        ((true, false), [1, 0])
    );
}

#[test]
fn keeping_what_a_refused_pass_wrote_is_refused() {
    let seen = refused_publication(native::CoverSeed::KeepRefused);
    assert_ne!(seen, ((true, false), [1, 0]), "the seed went unnoticed");
}

/// The keyed list's two rows survive a swap of their order, one keyed loop over an order
/// the state decides: the row that was first and covered is second and uncovered after it,
/// and the other, first now, is no header. With `seed` armed after the open: where it differs.
fn keyed_swap(seed: native::CoverSeed) -> Option<String> {
    let mut edited = Hosted::open(&plan(&source(&START)), "/");
    edited.engine.native_given.seed = seed;
    assert_eq!(edited.press("order-first"), Verdict::Accepted);
    let first = [edited.find("row-header"), edited.find("row-section")];
    assert_eq!(edited.grants("row-header"), (true, false));
    assert_eq!(edited.press("order-second"), Verdict::Accepted);
    let second = [edited.find("row-header"), edited.find("row-section")];
    assert_eq!(first, second, "both rows are the same nodes after the swap");
    let state = State {
        order: "second",
        ..START
    };
    let fresh = Hosted::open(&plan(&source(&state)), "/").observed();
    designed(&state, &fresh);
    difference(&edited.observed(), &fresh)
}

#[test]
fn a_keyed_swap_keeps_both_rows_and_moves_the_cover_with_the_tree() {
    if let Some(d) = keyed_swap(native::CoverSeed::None) {
        panic!("a swapped keyed list differs from one opened swapped: {d}");
    }
}

#[test]
fn keeping_the_cover_of_a_row_moved_second_is_refused() {
    assert!(
        keyed_swap(native::CoverSeed::KeepStale).is_some(),
        "the seed went unnoticed"
    );
}

/// The two statements every step keeps, judged after each step of drawn sequences.
#[path = "oracle_tests.rs"]
mod oracle;
