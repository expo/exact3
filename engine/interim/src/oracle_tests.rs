//! The two statements every native cover and block keeps, judged after every step of drawn
//! sequences:
//!
//! (a) after any accepted sequence of steps the session is what a fresh session opened in the
//! final state is: the tree, each cover, each block with its measured size, each bar's title
//! and items, what the host was told, and which controls accept input;
//!
//! (b) a refused step is no step: all of (a), each node's identity and the runner's state
//! included, is what it was before the step.
//!
//! The shapes are the ones a cover or a block reads and the explorer of `cover_tests` does not
//! draw: state owned by a conditional arm and a resize that removes the arm and is refused, two
//! retags in one turn of which the second is refused, a visibility binding on the header, on its
//! heading and on an ancestor, a header that is a layer opened and closed, and a keyed child that
//! names its own back navigation. A third judgement, the design's, catches what the edited and
//! the fresh session share.
use super::*;

const APP: &str = r#"shape Window
  width: number
routes nav
  home "/"
    detail "/detail"
component App
  resource viewport = exactViewport() as shape Window
  state broken = false
  state root = "section"
  state inner = "inner"
  state tag = "{tag}"
  state seen = "{seen}"
  state heading = "{heading}"
  state above = "{above}"
  state layer = "{layer}"
  state deep = "{deep}"
  state family = "Arial"
  action setTag(v: string)
    tag = v
  action setSeen(v: string)
    seen = v
  action setHeading(v: string)
    heading = v
  action setAbove(v: string)
    above = v
  action setLayer(v: string)
    layer = v
  action setDeep(v: string)
    deep = v
  action retag
    deep = "section"
    family = "Menlo"
    root = "dialog"
  action openLayer
    showModal("head")
  action closeLayer
    close("head")
  action pushDetail
    nav = push(nav, path("detail"))
  action goBack
    nav = back(nav)
  action breakTurn
    broken = true
  view
    column navigationBack="back" aria-label=(viewport.width == 500 ? "dialog" : root)
      for visit in stack(nav) key=visit.id
        if visit.name == "home"
          column navigationKey=`${visit.id}` visibility=above
            if layer == "popover"
              view aria-label="header" role="alertdialog" popover="manual" id="head" testId="layer"
                text "Layer" role="heading" aria-level=1
                button popovertarget="head" popovertargetaction="hide"
                  text "shut"
            if layer == "dialog"
              view aria-label="dialog" id="head" testId="layer"
                text "Layer" role="heading" aria-level=1
                button "shut" press=closeLayer testId="shut"
            if viewport.width != 400 && viewport.width != 500
              Head(tag=tag, seen=seen, heading=heading)
            view
              view aria-label=deep testId="deep"
                text "Deep" role="heading" aria-level=2
            text "Body" testId="body"
            text "Aside" aria-label="dialog" font-family=family testId="aside"
        if visit.name == "detail"
          column navigationKey=`${visit.id}` aria-description=inner
            view aria-label="header"
              text "Detail" role="heading" aria-level=1
            text "Detail body"
      column
        for i in range(broken ? -1 : 0) key=i
          text "Never"
BUTTONS
component Head
  props
    tag: string
    seen: string
    heading: string
  state title = "{title}"
  action rename
    title = "Edited"
  view
    if seen == "inherit"
      view aria-label=tag testId="header"
        text title role="heading" aria-level=1 visibility=heading
        text "Note"
        button "rename" press=rename testId="rename"
    else
      view aria-label=tag visibility=seen testId="header"
        text title role="heading" aria-level=1 visibility=heading
        text "Note"
        button "rename" press=rename testId="rename""#;

/// What the app is in: the state a fresh session is opened with, and what the host did.
#[derive(Clone, Debug, PartialEq)]
struct Shape {
    /// The header's tag; `header` is the route's bar where nothing stands before it.
    tag: &'static str,
    /// The header's `visibility`, or `inherit` where it has none of its own.
    seen: &'static str,
    /// Its heading's `visibility`.
    heading: &'static str,
    /// The route's `visibility`, an ancestor's.
    above: &'static str,
    /// What stands first in the route before the header: `none`, a header that is an alert
    /// popover, or a `dialog`; each with a heading.
    layer: &'static str,
    /// Whether that layer is open.
    open: bool,
    /// The tag of a box deeper in the page.
    deep: &'static str,
    /// The heading's text, state the header's arm owns.
    title: &'static str,
    /// The viewport's width: at 400 the header's arm is not shown (at 500 the root is a
    /// `dialog` too, which is refused).
    width: u32,
    /// The detail route, a keyed child that names its own back navigation, is pushed.
    pushed: bool,
    /// The deep `dialog` taken from its parent, under no root: a batch no plan writes.
    unhooked: bool,
}

const START: Shape = Shape {
    tag: "header",
    seen: "inherit",
    heading: "visible",
    above: "visible",
    layer: "none",
    open: false,
    deep: "dialog",
    title: "Home",
    width: 320,
    pushed: false,
    unhooked: false,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Tag(&'static str),
    Seen(&'static str),
    Heading(&'static str),
    Above(&'static str),
    Layer(&'static str),
    Deep(&'static str),
    Open,
    Close,
    Rename,
    /// One turn: the deep `dialog` a `section` and the root a `dialog`, which is refused.
    Retag,
    Push,
    Back,
    /// A turn the runner refuses.
    Break,
    Resize(u32),
    /// The `dialog` text moved into the body's text, an inline run: a batch no plan writes.
    Inline,
    /// The deep `dialog` taken from its parent, left under no root.
    Unhook,
    /// The `dialog` under no root made a root, which is refused.
    Attach,
}

const SHOWN: [&str; 2] = ["visible", "hidden"];

impl Step {
    fn all() -> Vec<Step> {
        let mut all = vec![];
        all.extend(["header", "section"].map(Step::Tag));
        all.extend(["inherit", "visible", "hidden"].map(Step::Seen));
        all.extend(SHOWN.map(Step::Heading));
        all.extend(SHOWN.map(Step::Above));
        all.extend(["none", "popover", "dialog"].map(Step::Layer));
        all.extend(["section", "dialog"].map(Step::Deep));
        all.extend([Step::Open, Step::Close, Step::Rename, Step::Retag]);
        all.extend([Step::Push, Step::Back, Step::Break, Step::Inline]);
        all.extend([Step::Unhook, Step::Attach]);
        all.extend([320, 400, 500].map(Step::Resize));
        all
    }

    /// The button that takes the step, for a turn.
    fn button(self) -> Option<String> {
        Some(match self {
            Step::Tag(v) => format!("tag-{v}"),
            Step::Seen(v) => format!("seen-{v}"),
            Step::Heading(v) => format!("heading-{v}"),
            Step::Above(v) => format!("above-{v}"),
            Step::Layer(v) => format!("layer-{v}"),
            Step::Deep(v) => format!("deep-{v}"),
            Step::Open => "openLayer".into(),
            Step::Close => "close".into(),
            Step::Rename => "rename".into(),
            Step::Retag => "retag".into(),
            Step::Push => "push".into(),
            Step::Back => "back".into(),
            Step::Break => "break".into(),
            Step::Resize(_) | Step::Inline | Step::Unhook | Step::Attach => return None,
        })
    }

    /// The call an app button makes, for a step an app button takes.
    fn call(self) -> Option<String> {
        Some(match self {
            Step::Tag(v) => format!("setTag(\"{v}\")"),
            Step::Seen(v) => format!("setSeen(\"{v}\")"),
            Step::Heading(v) => format!("setHeading(\"{v}\")"),
            Step::Above(v) => format!("setAbove(\"{v}\")"),
            Step::Layer(v) => format!("setLayer(\"{v}\")"),
            Step::Deep(v) => format!("setDeep(\"{v}\")"),
            Step::Open => "openLayer".into(),
            Step::Close => "closeLayer".into(),
            Step::Retag => "retag".into(),
            Step::Push => "pushDetail".into(),
            Step::Back => "goBack".into(),
            Step::Break => "breakTurn".into(),
            Step::Rename | Step::Resize(_) | Step::Inline | Step::Unhook | Step::Attach => {
                return None
            }
        })
    }

    /// What the step makes of `s`: `Some(Ok(next))` where it is accepted, `Some(Err(()))`
    /// where it is refused (a root that is a `dialog`, or a turn the runner refuses), and
    /// `None` where it cannot be taken or changes nothing.
    fn apply(self, s: &Shape) -> Option<Result<Shape, ()>> {
        let mut n = s.clone();
        let head = s.width != 400;
        // Under no root, the `dialog` is only made a root again, which is refused.
        match (self, s.unhooked) {
            (Step::Attach, true) => return Some(Err(())),
            (Step::Unhook, false) if s.deep == "dialog" && !s.open && !s.pushed => {
                n.unhooked = true;
                return Some(Ok(n));
            }
            (_, true) | (Step::Attach | Step::Unhook, false) => return None,
            _ => {}
        }
        // An open layer is modal: only its own close and a resize reach the app.
        if s.open && !matches!(self, Step::Close | Step::Resize(_)) {
            return None;
        }
        match self {
            Step::Tag(v) => n.tag = v,
            Step::Seen(v) => n.seen = v,
            Step::Heading(v) => n.heading = v,
            Step::Above(v) => n.above = v,
            Step::Layer(v) => (n.layer, n.open) = (v, false),
            Step::Deep(v) => n.deep = v,
            Step::Open if s.layer != "none" && !s.open && !s.pushed => n.open = true,
            Step::Close if s.open => n.open = false,
            // A press on the header's own button: the arm must be shown.
            Step::Rename if head && s.title != "Edited" && !s.pushed => n.title = "Edited",
            // The root a `dialog`: refused whatever the deep box was.
            Step::Retag | Step::Break | Step::Inline => return Some(Err(())),
            Step::Push if !s.pushed => n.pushed = true,
            Step::Back if s.pushed => n.pushed = false,
            Step::Resize(500) => return Some(Err(())),
            Step::Resize(w) => {
                n.width = w;
                // The arm's instance ends at 400, and its state with it.
                if w == 400 {
                    n.title = START.title;
                }
            }
            _ => return None,
        }
        // A resize to the width the session has is accepted and changes nothing: the old
        // width again after a refused one.
        let same = matches!(self, Step::Resize(w) if w == s.width);
        (n != *s || same).then_some(Ok(n))
    }
}

fn source(s: &Shape) -> String {
    let buttons: String = (Step::all().into_iter())
        .filter_map(|step| Some((step.button()?, step.call()?)))
        .map(|(id, call)| format!("        button \"{id}\" press={call} testId=\"{id}\"\n"))
        .collect();
    APP.replace("{title}", s.title)
        .replace("{tag}", s.tag)
        .replace("{seen}", s.seen)
        .replace("{heading}", s.heading)
        .replace("{above}", s.above)
        .replace("{layer}", s.layer)
        .replace("{deep}", s.deep)
        .replace("BUTTONS", &buttons)
}

/// The plan of `source`, a view's `aria-label` bound as its tag ([`plan`]), and the detail
/// route's `aria-description` bound as its `navigationBack`: a keyed child that names its own
/// back navigation, as a plan the compiler did not write may say.
fn shaped(s: &Shape) -> Vec<u8> {
    let mut plan = contract::compile(&source(s)).unwrap();
    let views: Vec<_> = (plan.nodes.iter())
        .filter(|n| {
            n.node_type == exact_kernel::NodeType::View as u8
                || n.node_type == exact_kernel::NodeType::Text as u8
        })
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
    for b in bindings.iter_mut() {
        if b.kind == exact_plan::BindingKind::Prop
            && b.id == exact_kernel::PropId::AccessibilityHint as u16
        {
            b.id = exact_kernel::PropId::NavigationBack as u16;
        }
    }
    plan.encode()
}

fn viewport(width: u32) -> Viewport {
    Viewport {
        width: width as f32,
        ..DEFAULT_VIEWPORT
    }
}

/// Every link, the lists entry included where `list`: a runner with it commits a checked
/// batch staged, one without it in one phase.
fn links(list: bool) -> Links {
    match list {
        true => Links::ALL,
        false => Links {
            runner: exact_runner::RunnerLinks {
                lists: None,
                ..Links::ALL.runner
            },
            ..Links::ALL
        },
    }
}

/// An engine of `bytes` at `width`, not yet opened, with dialog commands selected.
fn unopened(bytes: &[u8], width: u32, list: bool) -> Interim {
    let mut engine =
        Interim::from_plan(bytes, 7, Box::new(Fixed), viewport(width), links(list)).unwrap();
    assert!(engine.select_dialog_commands().unwrap());
    engine
}

impl Hosted {
    /// A session of `bytes` with every link, whose runner commits through the lists entry,
    /// staged, where `list`; else with no lists entry, so every commit is one-phase.
    fn open_shaped(bytes: &[u8], url: &str, width: u32, list: bool) -> Self {
        let mut hosted = Hosted {
            engine: unopened(bytes, width, list),
            shown: Snapshot::default(),
        };
        hosted.engine.open(url).unwrap();
        hosted.present();
        hosted
    }

    /// Take what the engine publishes: refused where it refuses to publish.
    fn publish(&mut self) -> Result<(), String> {
        if let Some(r) = self.engine.take_revision()? {
            self.shown.apply(&r).unwrap();
            let h = r.header;
            let ack = Acknowledgement::new(h.session, h.revision, h.generation);
            assert_eq!(self.engine.acknowledge(ack), Verdict::Accepted);
        }
        Ok(())
    }

    /// Take `step`: whether the session accepted it, its turn or resize and what it published.
    fn take(&mut self, step: Step) -> bool {
        let verdict = match step {
            Step::Resize(w) => self.engine.resize(viewport(w)),
            Step::Unhook | Step::Attach => {
                let ops = self.unhook_or_attach(step);
                let runner = self.engine.runner.as_mut().unwrap();
                match runner.commit_ops(ops) {
                    Ok(_) => Verdict::Accepted,
                    Err(_) => Verdict::CommitRefused,
                }
            }
            Step::Inline => {
                let mut find =
                    |id: &str| match self.engine.sync(Question::Find { test_id: id.into() }) {
                        Ok(Answered::Node(Some(node))) => node,
                        other => panic!("{id}: {other:?}"),
                    };
                let (body, aside) = (find("body"), find("aside"));
                let ops = vec![exact_kernel::Op::SetChildren {
                    id: body,
                    children: vec![aside],
                }];
                let runner = self.engine.runner.as_mut().unwrap();
                match runner.commit_ops(ops) {
                    Ok(_) => Verdict::Accepted,
                    Err(_) => Verdict::CommitRefused,
                }
            }
            step => {
                let Ok(Answered::Node(Some(node))) = self.engine.sync(Question::Find {
                    test_id: step.button().unwrap(),
                }) else {
                    return false;
                };
                assert_eq!(self.engine.post(Event::Press { node }), Verdict::Queued);
                self.engine.run()
            }
        };
        let published = self.publish();
        verdict == Verdict::Accepted && published.is_ok()
    }

    /// The batch that takes the deep `dialog` from its parent, or makes the `dialog` under no
    /// root a root.
    fn unhook_or_attach(&mut self, step: Step) -> Vec<exact_kernel::Op> {
        let k = self.engine.runner.as_ref().unwrap().kernel();
        if step == Step::Attach {
            let roots = k.roots();
            let id = (1..4096)
                .find(|&id| {
                    k.node(id).is_some_and(|n| {
                        n.parent.is_none()
                            && !roots.contains(&id)
                            && n.props.str(exact_kernel::PropId::SemanticTag) == Some("dialog")
                    })
                })
                .expect("a dialog under no root");
            return vec![exact_kernel::Op::AttachRoot { id }];
        }
        let Ok(Answered::Node(Some(deep))) = self.engine.sync(Question::Find {
            test_id: "deep".into(),
        }) else {
            panic!("the deep dialog");
        };
        let k = self.engine.runner.as_ref().unwrap().kernel();
        let parent = k.node(deep).and_then(|n| n.parent).expect("its parent");
        let children = k.node(parent).unwrap().children();
        vec![exact_kernel::Op::SetChildren {
            id: parent,
            children: children.into_iter().filter(|&c| c != deep).collect(),
        }]
    }

    /// Everything statement (a) compares, node ids replaced by their place in preorder:
    /// [`Hosted::observed`], each block's measured size, each route's bar as the kernel
    /// projects it, and whether each control accepts a press, as shown and as a native event.
    fn reading(&mut self) -> Vec<String> {
        let mut out = self.observed();
        let rename = self.engine.sync(Question::Find {
            test_id: "rename".into(),
        });
        let told = self.shown.tables();
        let place: BTreeMap<u32, usize> = (told.items.iter().enumerate())
            .map(|(i, item)| (item.node.node, i))
            .collect();
        let at = |id: u32| {
            place
                .get(&id)
                .map_or(format!("unshown {id}"), |i| i.to_string())
        };
        let ats = |ids: &[u32]| ids.iter().map(|id| at(*id)).collect::<Vec<_>>();
        let pressed = self.engine.native_pressed();
        let revision = self.shown.header.revision;
        if let Ok(Answered::Node(Some(node))) = rename {
            out.push(format!("rename {}", at(node)));
        }
        let k = self.engine.runner.as_ref().unwrap().kernel();
        for item in &told.items {
            if let Some(size) = k.host_block_size(item.node.node) {
                out.push(format!("size {} {size:?}", at(item.node.node)));
            }
        }
        for (c, _) in told.sides.chrome.values() {
            let shape = k.route_bar(c.node, &|id| pressed.contains(&id));
            out.push(match shape {
                None => format!("bar route={} none", at(c.node)),
                Some(s) => format!(
                    "bar route={} header={} heading={:?} level={} leading={:?} trailing={:?} items={:?} tap={:?}",
                    at(c.node),
                    at(s.header),
                    s.heading.map(at),
                    s.level,
                    ats(&s.leading),
                    ats(&s.trailing),
                    ats(&s.items),
                    s.tap.map(at),
                ),
            });
        }
        let controls: Vec<(u32, u32)> = (told.items.iter())
            .filter(|i| {
                i.node.flags & (exact_scene::flag::PRESSABLE | exact_scene::flag::EDITABLE) != 0
            })
            .map(|i| (i.node.node, i.node.generation))
            .collect();
        for (node, generation) in controls {
            let runner = self.engine.runner.as_ref().unwrap();
            let shown = layout::shown(
                &self.engine,
                runner,
                revision,
                generation,
                Event::Press { node },
            )
            .is_ok();
            let target = exact_scene::Target::new(revision, node, generation);
            let native = (self.engine)
                .check_core_native_target(target, exact_scene::NativeEvent::Activate)
                .is_ok();
            out.push(format!("input {} shown={shown} native={native}", at(node)));
        }
        out
    }

    /// What statement (b) compares besides the reading: each shown node's id and generation,
    /// the runner's declared state, and the native pass's record.
    fn identity(&self) -> Vec<String> {
        let mut out: Vec<String> = (self.shown.tables().items.iter())
            .enumerate()
            .map(|(i, item)| format!("id {i} = {} gen {}", item.node.node, item.node.generation))
            .collect();
        let runner = self.engine.runner.as_ref().unwrap();
        for (name, value) in runner.declared_state() {
            out.push(format!("state {name} = {value:?}"));
        }
        let given = &self.engine.native_given;
        out.push(format!("given {:?} {:?}", given.covers, given.blocks));
        // The tables a turn can grow before its check: the runtime font interner's lists and
        // its map from a list to its id, and the kernel's table of system stacks.
        out.push(format!("fonts {:?}", runner.runtime_font_stacks()));
        out.push(format!("font ids {:?}", runner.runtime_font_ids()));
        out.push(format!("stacks {}", runner.kernel().system_stack_count()));
        out.push(format!("roots {:?}", runner.kernel().roots()));
        out
    }
}

/// What the design says of `s`, of a session in it: the home route's bar title and whether its
/// header is covered, the detail route's when pushed, and whether the header's button accepts a
/// press (exactly when it is shown, not covered and on the selected route). `None` where it
/// holds.
fn designed(s: &Shape, seen: &[String]) -> Option<String> {
    let all = seen.join("\n");
    let head = s.width != 400;
    // The header's own `visibility`, else its ancestor's: what its button inherits.
    let shown = (if s.seen == "inherit" { s.above } else { s.seen }) == "visible";
    let covered = head && s.layer == "none" && s.tag == "header" && shown && s.heading == "visible";
    let mut want = vec![format!("{:?}", if covered { s.title } else { "" })];
    if s.pushed {
        want.push("\"Detail\"".into());
    }
    want.sort();
    let mut got = titles(seen);
    got.sort();
    if got != want {
        return Some(format!("titles {got:?}, the design's {want:?}:\n{all}"));
    }
    let count = usize::from(covered) + usize::from(s.pushed);
    if lines(seen, "covered ").len() != count {
        return Some(format!("{count} covered rows by the design:\n{all}"));
    }
    if head {
        let accepts = shown && !covered && !s.pushed;
        let rename = lines(seen, "rename ").first().map(|l| l[7..].to_string());
        let line =
            rename.and_then(|at| (seen.iter()).find(|l| l.starts_with(&format!("input {at} "))));
        let ok = format!("shown={accepts} native=");
        if !line.is_some_and(|l| l.contains(&ok)) {
            return Some(format!(
                "the header's button accepts a press: {line:?}, the design's {accepts}:\n{all}"
            ));
        }
    }
    None
}

/// Which statement a sequence fails, after which step, and how.
#[derive(Debug)]
struct Failure {
    statement: &'static str,
    at: usize,
    what: String,
}

/// Readings of sessions opened in a shape, by shape and path.
type Opened = BTreeMap<String, Vec<String>>;

/// A session opened in `s` and read: a layer open is opened by its own step after the open.
fn fresh(s: &Shape, opened: &mut Opened, list: bool) -> Vec<String> {
    let key = format!("{list} {s:?}");
    if let Some(seen) = opened.get(&key) {
        return seen.clone();
    }
    let closed = Shape {
        open: false,
        unhooked: false,
        ..s.clone()
    };
    let url = if s.pushed { "/detail" } else { "/" };
    let mut session = Hosted::open_shaped(&shaped(&closed), url, s.width, list);
    if s.open {
        assert!(session.take(Step::Open), "a fresh session opens its layer");
    }
    if s.unhooked {
        assert!(
            session.take(Step::Unhook),
            "a fresh session unhooks its dialog"
        );
    }
    let seen = session.reading();
    opened.insert(key, seen.clone());
    seen
}

/// A seeded mutation armed on the edited session after its open.
type Arm = fn(&mut Hosted);

/// Take `steps` from `START`, judging after each: the first failure, by statement.
fn judge(start: &[u8], steps: &[Step], opened: &mut Opened, list: bool) -> Option<Failure> {
    judge_armed(start, steps, opened, |_| {}, list)
}

/// [`judge`], with `arm` applied to the edited session.
fn judge_armed(
    start: &[u8],
    steps: &[Step],
    opened: &mut Opened,
    arm: Arm,
    list: bool,
) -> Option<Failure> {
    let mut edited = Hosted::open_shaped(start, "/", START.width, list);
    arm(&mut edited);
    let mut shape = START;
    for (at, &step) in steps.iter().enumerate() {
        let fail = |statement, what| {
            Some(Failure {
                statement,
                at,
                what,
            })
        };
        let before = (edited.reading(), edited.identity());
        let accepted = edited.take(step);
        match step.apply(&shape).expect("a drawn step can be taken") {
            Ok(next) => {
                if !accepted {
                    return fail("a", format!("{step:?} was refused"));
                }
                shape = next;
                let read = edited.reading();
                let expected = fresh(&shape, opened, list);
                if let Some(d) = difference(&read, &expected) {
                    return fail("a", d);
                }
                if let Some(d) = designed(&shape, &read) {
                    return fail("design", d);
                }
            }
            Err(()) => {
                if accepted {
                    return fail("b", format!("{step:?} was accepted"));
                }
                let after = (edited.reading(), edited.identity());
                let joined = |(r, i): &(Vec<String>, Vec<String>)| [r.clone(), i.clone()].concat();
                if let Some(d) = difference(&joined(&after), &joined(&before)) {
                    return fail("b", d);
                }
            }
        }
    }
    None
}

/// The steps that can follow `s`.
fn next(s: &Shape) -> Vec<(Step, Option<Shape>)> {
    (Step::all().into_iter())
        .filter_map(|step| Some((step, step.apply(s)?.ok())))
        .collect()
}

/// The sequences the readers drew, by the reader's case, each from `START`.
fn readers() -> Vec<(&'static str, Vec<Step>)> {
    use Step::*;
    vec![
        // State edited in the arm, a refused resize that removes the arm, the old width again.
        (
            "an edit survives a refused resize",
            vec![Rename, Resize(500), Resize(320)],
        ),
        // A laid out `dialog` and the root retagged in one turn, the second refused.
        ("a refused retag keeps the block's size", vec![Retag]),
        // Visibility on the heading, the header and an ancestor, the header's button pressed.
        (
            "hiding the heading gives the button back",
            vec![Heading("hidden")],
        ),
        ("hiding the header", vec![Seen("hidden"), Seen("inherit")]),
        (
            "hiding an ancestor",
            vec![Above("hidden"), Above("visible")],
        ),
        // A header that is a popover, or a `dialog` first, opened and closed.
        (
            "a popover header opened and closed",
            vec![Layer("popover"), Open, Close],
        ),
        (
            "a dialog first opened and closed",
            vec![Layer("dialog"), Open, Close],
        ),
        // The keyed child that names its own back navigation, pushed.
        ("a keyed child with its own back", vec![Push]),
        // A tagged view under no root, made a root: refused on both paths.
        ("a dialog under no root made a root", vec![Unhook, Attach]),
    ]
}

/// Every sequence of one and two steps from `START`, the readers', then `random` of three to
/// six steps from a fixed generator.
fn sequences(random: usize) -> Vec<Vec<Step>> {
    let mut out: Vec<Vec<Step>> = readers().into_iter().map(|(_, s)| s).collect();
    for (a, s) in next(&START) {
        out.push(vec![a]);
        for (b, _) in next(&s.clone().unwrap_or(START)) {
            out.push(vec![a, b]);
        }
    }
    let mut x: u64 = 0x2545_f491_4f6c_dd1d;
    let mut draw = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    };
    for _ in 0..random {
        let (mut shape, mut steps) = (START, Vec::new());
        for _ in 0..3 + draw(4) {
            let options = next(&shape);
            let (step, after) = options[draw(options.len())].clone();
            steps.push(step);
            shape = after.unwrap_or(shape);
        }
        out.push(steps);
    }
    out
}

/// The failures of every drawn sequence: how many sequences fail each judgement, and the
/// shortest failing prefix and its difference for each statement and step kind.
fn explore(random: usize, list: bool) -> (usize, BTreeMap<&'static str, usize>, Vec<String>) {
    explore_armed(random, |_| {}, list)
}

/// [`explore`], with `arm` applied to each edited session.
fn explore_armed(
    random: usize,
    arm: Arm,
    list: bool,
) -> (usize, BTreeMap<&'static str, usize>, Vec<String>) {
    let start = shaped(&START);
    let mut opened = Opened::new();
    let (mut drawn, mut counts) = (0, BTreeMap::new());
    let mut shortest: BTreeMap<(&str, String), (Vec<Step>, String)> = BTreeMap::new();
    for steps in sequences(random) {
        drawn += 1;
        let Some(f) = judge_armed(&start, &steps, &mut opened, arm, list) else {
            continue;
        };
        *counts.entry(f.statement).or_default() += 1;
        let prefix = steps[..=f.at].to_vec();
        let kind = format!("{:?}", steps[f.at])
            .split('(')
            .next()
            .unwrap()
            .to_string();
        let row = shortest
            .entry((f.statement, kind))
            .or_insert_with(|| (prefix.clone(), f.what.clone()));
        if prefix.len() < row.0.len() {
            *row = (prefix, f.what);
        }
    }
    let report = (shortest.into_iter())
        .map(|((statement, kind), (steps, what))| {
            let first = what.lines().next().unwrap_or_default();
            format!("({statement}) after {kind}: shortest {steps:?}\n  {first}")
        })
        .collect();
    (drawn, counts, report)
}

/// Each reader's case: whether its sequence fails, and the statement and first line it fails
/// with, or what the session read where it holds.
fn cases(list: bool) -> Vec<String> {
    let start = shaped(&START);
    let mut opened = Opened::new();
    (readers().into_iter())
        .map(
            |(case, steps)| match judge(&start, &steps, &mut opened, list) {
                Some(f) => format!(
                    "{case}: {steps:?} fails ({}) after step {}: {}",
                    f.statement,
                    f.at + 1,
                    f.what.lines().next().unwrap_or_default()
                ),
                None => format!("{case}: {steps:?} holds"),
            },
        )
        .collect()
}

/// Every drawn sequence, on a runner with the lists entry, whose checked commits are staged,
/// and on one without it, whose commits are one-phase.
#[test]
fn every_drawn_sequence_keeps_both_statements_and_the_design() {
    for list in [true, false] {
        let (drawn, counts, report) = explore(160, list);
        println!("list {list}: {drawn} sequences drawn; failing by judgement: {counts:?}");
        for line in cases(list) {
            println!("{line}");
        }
        assert!(counts.is_empty(), "list {list}: {}", report.join("\n"));
    }
}

/// A keyed root with nothing to cover or block: an edit makes no native walk.
#[cfg(debug_assertions)]
#[test]
fn a_keyed_root_with_nothing_to_cover_is_not_walked() {
    let source = r#"component App
  state draft = ""
  action edit(value: string)
    draft = value
  view
    view navigationKey="home"
      input value=draft input=edit testId="field" aria-label="Draft"
      text "Body"
"#;
    let mut page = Hosted::open(&plan(source), "/");
    let before = page.engine.native_given.work;
    page.type_into("field", "x");
    assert_eq!(page.engine.native_given.work - before, 0, "nodes walked");
}

/// Whether the sequences of one and two steps and the readers' find `arm` on the staged and
/// the one-phase path: each seed below is a repair undone, and on each path some drawn
/// sequence must fail with it.
fn noticed(arm: Arm) -> bool {
    [true, false].into_iter().all(|list| {
        let (_, counts, report) = explore_armed(0, arm, list);
        println!("list {list}: {counts:?}\n{}", report.join("\n"));
        !counts.is_empty()
    })
}

/// The native check as it read a staged commit before the commit kept the roots it added:
/// with nothing pending, the batch read without its attachments.
const UNKEPT: exact_runner::runner::TreeCheck = exact_runner::runner::TreeCheck {
    asks: |k, ops| k.asks_targets(ops),
    check: |k, pending, ops| {
        let read: Vec<_> = (ops.iter())
            .filter(|op| !pending.is_empty() || !matches!(op, exact_kernel::Op::AttachRoot { .. }))
            .cloned()
            .collect();
        k.proposed(pending, |tree| tree.target_refusal(&read))?
    },
};

/// A `dialog` under no root made a root is refused, on a runner with the lists entry, whose
/// check reads the staged tree after the write, and on one without it, whose check reads the
/// tree the batch proposes: nothing is published and the session is as before it.
#[test]
fn a_new_root_the_host_refuses_is_refused_with_or_without_a_list() {
    for list in [true, false] {
        let mut page = Hosted::open_shaped(&shaped(&START), "/", START.width, list);
        assert!(
            page.take(Step::Unhook),
            "list {list}: the dialog is unhooked"
        );
        let before = (page.reading(), page.identity());
        assert!(
            !page.take(Step::Attach),
            "list {list}: the attachment is refused"
        );
        assert_eq!((page.reading(), page.identity()), before, "list {list}");
    }
}

/// The staged check that knows no root its commit added is refused: on the staged path some
/// drawn sequence fails with it.
#[test]
fn a_staged_check_blind_to_the_roots_it_added_is_refused() {
    let arm: Arm = |page| (page.engine.runner.as_mut().unwrap()).set_tree_check(Some(UNKEPT));
    let (_, counts, report) = explore_armed(0, arm, true);
    println!("{counts:?}\n{}", report.join("\n"));
    assert!(!counts.is_empty(), "the seed went unnoticed");
}

/// The runner's tree check removed, so the native pass meets the refused tree itself.
fn unchecked(page: &mut Hosted) {
    (page.engine.runner.as_mut().unwrap()).set_tree_check(None);
}

/// Without the runner's check of a commit's tree, a refused step is a commit the pass refuses
/// after the runner kept it.
#[test]
fn a_step_unchecked_by_the_runner_is_refused() {
    assert!(noticed(unchecked), "the seed went unnoticed");
}

/// The runner's check asked of the tree as it stands, not the tree the batch proposes.
fn stale(page: &mut Hosted) {
    let check = exact_runner::runner::TreeCheck {
        check: |k, _, ops| (native::TREE_CHECK.check)(k, &[], ops),
        ..native::TREE_CHECK
    };
    (page.engine.runner.as_mut().unwrap()).set_tree_check(Some(check));
}

/// A one-phase commit's check that reads the tree before the batch, not the one it proposes,
/// misses the retag that makes a root a `dialog`: the pass refuses it after the runner kept it,
/// and the session differs or no longer reads.
#[test]
fn a_one_phase_check_of_the_tree_before_the_batch_is_refused() {
    let explored = std::panic::catch_unwind(|| explore_armed(0, stale, false));
    let noticed = explored.map_or(true, |(_, counts, report)| {
        println!("{counts:?}\n{}", report.join("\n"));
        !counts.is_empty()
    });
    assert!(noticed, "the seed went unnoticed");
}

/// The runner's check asked only of the nodes whose tag, role or popover a batch writes and
/// the roots it makes, not of what it places.
fn named_only(page: &mut Hosted) {
    let check = exact_runner::runner::TreeCheck {
        asks: |_, ops| {
            use exact_kernel::{Op, PropId};
            ops.iter().any(|op| match op {
                Op::SetProp { prop, .. } | Op::ClearProp { prop, .. } => matches!(
                    prop,
                    PropId::SemanticTag | PropId::AccessibilityRole | PropId::Popover
                ),
                Op::AttachRoot { .. } => true,
                _ => false,
            })
        },
        ..native::TREE_CHECK
    };
    (page.engine.runner.as_mut().unwrap()).set_tree_check(Some(check));
}

/// A check asked only of the nodes a batch names misses the batch that moves a granted
/// `dialog` into a paragraph: the step is kept, or the pass refuses it after the runner did.
#[test]
fn a_check_asked_only_of_named_nodes_is_refused() {
    let explored = std::panic::catch_unwind(|| noticed(named_only));
    assert!(explored.unwrap_or(true), "the seed went unnoticed");
}

/// The measured sizes of the session's blocks.
fn sizes(page: &mut Hosted) -> Vec<String> {
    (page.reading().into_iter())
        .filter(|line| line.starts_with("size "))
        .collect()
}

/// Without the runner's check, the native pass refuses a retag before it writes, so the
/// `dialog` it would take the block from keeps its measured size; written first, it is given
/// the block again as a new one, with no size measured.
#[test]
fn a_pass_that_writes_before_it_asks_is_refused() {
    let retag = |seed| {
        let mut page = Hosted::open_shaped(&shaped(&START), "/", START.width, true);
        unchecked(&mut page);
        page.engine.native_given.seed = seed;
        let before = sizes(&mut page);
        assert!(!page.take(Step::Retag), "the retag is refused");
        let after = sizes(&mut page);
        difference(&after, &before)
    };
    if let Some(d) = retag(native::CoverSeed::None) {
        panic!("a refused retag changed a measured size: {d}");
    }
    let seen = retag(native::CoverSeed::WriteFirst);
    assert!(seen.is_some(), "the seed went unnoticed");
}

/// The covered-header cache read without computed `visibility` is refused.
#[cfg(debug_assertions)]
#[test]
fn a_header_cache_blind_to_inherited_visibility_is_refused() {
    let blind = |page: &mut Hosted| page.engine.seed_input_admission(Facts::HEADER_FACTS);
    assert!(noticed(blind), "the seed went unnoticed");
}

/// Input admitted to a control `visibility` hides is refused.
#[cfg(debug_assertions)]
#[test]
fn input_to_a_hidden_control_is_refused() {
    let blind = |page: &mut Hosted| page.engine.seed_input_admission(Facts::ACCEPT_HIDDEN);
    assert!(noticed(blind), "the seed went unnoticed");
}

/// The plan of [`WIDENED`], with a list in its route where `list`, opened with the links it
/// requires: with a list its runner commits through the lists entry, staged; without one, in
/// one phase, the native host's check asked of the tree the batch proposes before it writes.
fn widened(list: bool) -> Hosted {
    let rows = r#"        list virtualized=true height=60 estimated-item-height=20
          for j in range(4) key=j
            text "row"
"#;
    let bytes = plan(&format!("{WIDENED}{}", if list { rows } else { "" }));
    let links = Interim::required_links(&bytes).unwrap();
    let engine = Interim::from_plan(&bytes, 7, Box::new(Fixed), DEFAULT_VIEWPORT, links).unwrap();
    let mut page = Hosted {
        engine,
        shown: Snapshot::default(),
    };
    page.engine.open("/").unwrap();
    page.present();
    page
}

/// A turn whose tree the native host refuses is refused before the document advances, on a
/// plan with a list and on one without: the turn is refused, nothing is published, and the
/// tree, each node's identity, the runner's state and the native record are as before it.
#[test]
fn a_native_refusal_with_or_without_a_list_leaves_the_session_as_before() {
    for list in [false, true] {
        let mut page = widened(list);
        let before = (page.reading(), page.identity());
        let widen = page.find("widen");
        let pressed = page.engine.post(Event::Press { node: widen });
        assert_eq!(pressed, Verdict::Queued);
        assert_eq!(page.engine.run(), Verdict::CommitRefused, "list {list}");
        assert!(
            page.engine.take_revision().unwrap().is_none(),
            "list {list}"
        );
        assert_eq!((page.reading(), page.identity()), before, "list {list}");
        assert_eq!(page.press("narrow"), Verdict::Accepted, "list {list}");
        assert_eq!((page.reading(), page.identity()), before, "list {list}");
    }
}

/// A session opened at a width whose first tree the native host refuses (the root a
/// `dialog`) is refused as an open, naming the host's refusal, with the lists entry and
/// without it: the boot's first commit is checked as every later one is, so no session the
/// host cannot present opens.
fn open_refused(late: bool) -> Vec<String> {
    let mut out = vec![];
    for list in [true, false] {
        let mut engine = unopened(&shaped(&START), 500, list);
        if late {
            engine.native_given.seed = native::CoverSeed::CheckAfterBoot;
        }
        let opened = engine.open("/");
        let revision = engine.take_revision().map(|r| r.map(|r| r.header.revision));
        let named = opened
            .as_ref()
            .is_err_and(|r| r.detail.contains("a root is laid out in its offer"));
        if !named || engine.runner.is_some() {
            out.push(format!(
                "list {list}: open {opened:?}, then revision {revision:?}"
            ));
        }
    }
    out
}

#[test]
fn an_open_whose_first_tree_the_host_refuses_is_refused_by_name() {
    let failures = open_refused(false);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The check installed after the boot's first commit, as a session's later commits have it.
#[test]
fn a_check_installed_after_the_first_commit_is_refused() {
    assert!(!open_refused(true).is_empty(), "the seed went unnoticed");
}
