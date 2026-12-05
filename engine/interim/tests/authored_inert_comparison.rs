#![cfg(exact_native)]

use std::collections::BTreeMap;

use exact_engine_api::*;
use exact_engine_images::ImageScene;
use exact_engine_interim::{CapturedInputs, Interim, Links, DEFAULT_VIEWPORT};
use exact_kernel::{Op, PropId};
use exact_scene::{NativeEvent, Observed, Phase, Snapshot, Target, Text};
use exact_scene_focus::{find, Applied, Publisher, Query, Target as FocusTarget};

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

type Captured = Interim<CapturedInputs<false, true>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Branch,
    Button,
    Link,
    Scroll,
    Field,
    Group,
    Tab,
    Paragraph,
    Inline,
}

struct Site {
    parent: Option<usize>,
    kind: Kind,
    node: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Navigation {
    Plain,
    Page,
    Push,
    GuardedPush,
    Sheet,
    NestedSheets,
    CoverNestedSheets,
}

struct Shape {
    navigation: Navigation,
    sites: Vec<Site>,
    preorder: Vec<usize>,
    entries: Vec<(usize, bool)>,
    covered: Option<usize>,
    scope: usize,
}

impl Shape {
    fn nodes(&self) -> impl Iterator<Item = (usize, &Site)> {
        self.sites.iter().enumerate()
    }

    fn ancestors(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(i), |&at| self.sites[at].parent)
    }

    fn covers(&self, i: usize) -> bool {
        self.ancestors(i).any(|at| self.covered == Some(at))
    }

    fn inert(&self, i: usize, authored: u64) -> bool {
        if self.covers(i) {
            return true;
        }
        for at in self.ancestors(i) {
            if authored & (1 << at) != 0 {
                return true;
            }
            if self.entries.contains(&(at, true)) {
                break;
            }
        }
        false
    }
}

fn fixture(navigation: Navigation) -> (Captured, Shape) {
    fixture_with_writes(navigation, false)
}

fn fixture_with_writes(navigation: Navigation, writes: bool) -> (Captured, Shape) {
    fixture_with_links(navigation, writes, Links::ALL)
}

fn fixture_with_links(navigation: Navigation, writes: bool, links: Links) -> (Captured, Shape) {
    let mut tree = vec![(None, Kind::Branch)];
    let branch = |tree: &mut Vec<_>, parent| {
        let index = tree.len();
        tree.push((Some(parent), Kind::Branch));
        index
    };
    let routed = navigation != Navigation::Plain;
    let page = branch(&mut tree, 0);
    let outlet = branch(&mut tree, page);
    let sheet = matches!(
        navigation,
        Navigation::Sheet | Navigation::NestedSheets | Navigation::CoverNestedSheets
    )
    .then(|| branch(&mut tree, outlet));
    let inner_outlet = sheet.map(|parent| branch(&mut tree, parent));
    let nested = matches!(
        navigation,
        Navigation::NestedSheets | Navigation::CoverNestedSheets
    )
    .then(|| branch(&mut tree, inner_outlet.unwrap()));
    let guarded = navigation == Navigation::GuardedPush;
    let push = matches!(
        navigation,
        Navigation::Push | Navigation::GuardedPush | Navigation::CoverNestedSheets
    )
    .then(|| branch(&mut tree, 0));
    let surfaces: Vec<_> = [Some(page), sheet, nested, push]
        .into_iter()
        .flatten()
        .collect();
    let mut guard = None;
    for surface in surfaces {
        let contents = branch(&mut tree, surface);
        if guarded && surface == page {
            guard = Some(tree.len());
        }
        let group = tree.len() + 4;
        tree.extend([
            (Some(contents), Kind::Button),
            (Some(contents), Kind::Field),
            (Some(contents), Kind::Link),
            (Some(contents), Kind::Scroll),
            (Some(contents), Kind::Group),
            (Some(group), Kind::Tab),
            (Some(group), Kind::Tab),
        ]);
    }
    let paragraph = tree.len();
    tree.extend([
        (Some(page), Kind::Paragraph),
        (Some(paragraph), Kind::Inline),
        (Some(paragraph), Kind::Inline),
    ]);

    let mut source = String::new();
    if routed {
        source += r#"routes nav
  home "/"
  sheet "/sheet"
  nested "/nested"
  pushed "/pushed"
"#;
    }
    source += "component App\n  state n = 0\n";
    let effect = if writes {
        "    n = n + 1\n"
    } else {
        "    n = n\n"
    };
    for action in ["press", "edit(value: string)", "hover(entered: bool)"] {
        source += &format!("  action {action}\n{effect}");
    }
    if routed {
        source += r#"  action follow(url: string)
    n = n
  action openSheet
    nav = push(nav, "/sheet")
  action openNested
    nav = push(nav, "/nested")
  action openPush
    nav = push(nav, "/pushed")
"#;
    }
    source += "  view\n";
    let mut path = vec![0];
    let mut preorder = Vec::with_capacity(tree.len());
    while let Some(i) = path.pop() {
        preorder.push(i);
        let (parent, kind) = tree[i];
        let depth = std::iter::successors(parent, |&p| tree[p].0).count();
        let form = match kind {
            Kind::Branch if guarded && i == 0 => {
                "column navigate=follow navigationKey=\"root\" navigationBack=\"back\""
            }
            Kind::Branch if routed && i == 0 => "column navigate=follow navigationKey=\"root\"",
            Kind::Branch => "column",
            Kind::Button if guard == Some(i) => "button \"Press\" id=\"back\" press=press height=24",
            Kind::Button => "button \"Press\" press=press height=24",
            Kind::Link if routed => "link href=\"/sheet\" aria-label=\"Link\" height=24",
            Kind::Link => "column height=24",
            Kind::Scroll => "scroll height=30 width=100",
            Kind::Field => "input type=\"text\" keydown=edit hover=hover input=edit submit=press focus=press blur=press height=24 aria-label=\"Field\"",
            Kind::Group => "column role=\"tablist\"",
            Kind::Tab => "button \"Tab\" role=\"tab\" press=press height=24",
            Kind::Paragraph => "text",
            Kind::Inline if i == paragraph + 1 => "text \"public\"",
            Kind::Inline => "text \"private\"",
        };
        use std::fmt::Write;
        writeln!(
            source,
            "{:width$}{form} testId=\"n{i}\"",
            "",
            width = 4 + depth * 2
        )
        .unwrap();
        if kind == Kind::Scroll {
            writeln!(
                source,
                "{:width$}view height=250",
                "",
                width = 6 + depth * 2
            )
            .unwrap();
        }
        path.extend(
            tree.iter()
                .enumerate()
                .rev()
                .filter_map(|(child, (p, _))| (*p == Some(i)).then_some(child)),
        );
    }
    if routed {
        source += r#"      button "Open sheet" press=openSheet testId="open-sheet"
      button "Open nested" press=openNested testId="open-nested"
      button "Open push" press=openPush testId="open-push"
"#;
    }
    let bytes = contract::compile(&source)
        .unwrap_or_else(|err| panic!("{err:?}\n{source}"))
        .encode();
    let mut engine =
        Captured::from_captured_plan::<true>(&bytes, 7, Box::new(Fixed), DEFAULT_VIEWPORT, links)
            .unwrap();
    if guarded {
        assert!(!engine.select_dialog_commands().unwrap());
    }
    engine.install_field_policy();
    engine.install_key_receiver();
    engine.install_hover_receiver();
    engine.install_field_submit();
    engine.open("/").unwrap();
    let locate = |engine: &mut Captured, test_id: String| {
        let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
            test_id: test_id.clone(),
        }) else {
            panic!("{test_id} must be mounted")
        };
        node
    };
    for (present, driver) in [
        (sheet.is_some(), "open-sheet"),
        (nested.is_some(), "open-nested"),
        (push.is_some(), "open-push"),
    ] {
        if present {
            let node = locate(&mut engine, driver.into());
            assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
        }
    }
    let indices: Vec<_> = (0..tree.len())
        .map(|i| locate(&mut engine, format!("n{i}")))
        .collect();

    let entries: Vec<_> = [
        routed.then_some((page, false)),
        sheet.map(|i| (i, true)),
        nested.map(|i| (i, true)),
        push.map(|i| (i, false)),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut ops = vec![];
    for i in [routed.then_some(0), routed.then_some(outlet), inner_outlet]
        .into_iter()
        .flatten()
    {
        ops.push(Op::SetProp {
            id: indices[i],
            prop: PropId::NavigationBack,
            value: "back".into(),
        });
    }
    let facts = engine.scene_facts();
    assert_eq!(entries.len(), facts.visits.len());
    for (&(i, sheet), (visit, _)) in entries.iter().zip(facts.visits) {
        ops.push(Op::SetProp {
            id: indices[i],
            prop: PropId::NavigationKey,
            value: visit.to_string().into(),
        });
        if sheet {
            ops.push(Op::SetProp {
                id: indices[i],
                prop: PropId::NavigationPresentation,
                value: "modal".into(),
            });
        }
    }
    if !ops.is_empty() {
        commit(&mut engine, &ops);
    }
    let scope = entries.last().map_or(0, |&(site, _)| site);
    let sites = tree
        .into_iter()
        .zip(indices)
        .map(|((parent, kind), node)| Site { parent, kind, node })
        .collect();
    (
        engine,
        Shape {
            navigation,
            sites,
            preorder,
            entries,
            covered: push.map(|_| page),
            scope,
        },
    )
}

fn commit(engine: &mut Captured, ops: &[Op]) {
    let verdict = engine.image_turn(Cause::Event(Event::Press { node: 0 }), |kernel| {
        kernel.apply(0, kernel.epoch() + 1, ops).unwrap();
        Verdict::Accepted
    });
    assert_eq!(verdict, Verdict::Accepted);
}

fn set(engine: &mut Captured, shape: &Shape, before: u64, after: u64) {
    let ops: Vec<_> = shape
        .nodes()
        .filter_map(|(i, site)| {
            let bit = 1 << i;
            (before & bit != after & bit).then(|| {
                if after & bit != 0 {
                    Op::SetProp {
                        id: site.node,
                        prop: PropId::Inert,
                        value: true.into(),
                    }
                } else {
                    Op::ClearProp {
                        id: site.node,
                        prop: PropId::Inert,
                    }
                }
            })
        })
        .collect();
    if !ops.is_empty() {
        commit(engine, &ops);
    }
}

#[derive(Default)]
struct Counts {
    doors: BTreeMap<&'static str, (usize, usize, usize, String)>,
    states: usize,
    flights: usize,
}

impl Counts {
    fn check(
        &mut self,
        door: &'static str,
        expected: bool,
        actual: bool,
        case: impl FnOnce() -> String,
    ) {
        let (asked, admitted, errors, first) = self.doors.entry(door).or_default();
        *asked += 1;
        *admitted += usize::from(actual);
        if expected != actual {
            *errors += 1;
            if first.is_empty() {
                *first = format!("{} expected={expected} actual={actual}", case());
            }
        }
    }
}

fn send(engine: &mut Captured, target: Target, input: Event) -> bool {
    let identity = engine.shown_identity();
    assert_eq!(
        engine.post_shown(identity, target.revision, target.generation, input),
        Verdict::Queued
    );
    engine.run() == Verdict::Accepted
}

fn probe(
    engine: &mut Captured,
    images: &ImageScene,
    shape: &Shape,
    held: &Snapshot,
    before: u64,
    after: u64,
    counts: &mut Counts,
    repeat: u32,
) {
    for (i, site) in shape.nodes() {
        let live = !shape.inert(i, before) && !shape.inert(i, after);
        let case = || {
            format!(
                "{:?} send={repeat} site={i} before={before:#x} after={after:#x}",
                shape.navigation
            )
        };
        let Some(item) = held.item(site.node) else {
            assert!(site.kind == Kind::Inline);
            continue;
        };
        let target = Target::new(held.header.revision, site.node, item.node.generation);
        let press = matches!(site.kind, Kind::Button | Kind::Tab);
        let field = site.kind == Kind::Field;
        if press || field {
            let input = if press {
                Event::Press { node: site.node }
            } else {
                Event::Text {
                    node: site.node,
                    text: "edit".into(),
                }
            };
            counts.check(
                if press { "shown press" } else { "shown edit" },
                live,
                send(engine, target, input),
                case,
            );
        }
        let native = |kind, value: &str| Event::Native {
            target,
            kind,
            request: 1,
            value: value.into(),
        };
        if press {
            for (door, kind) in [
                ("activate", NativeEvent::Activate),
                ("close", NativeEvent::Close),
                ("request close", NativeEvent::RequestClose),
            ] {
                counts.check(door, live, send(engine, target, native(kind, "")), case);
            }
        }
        if site.kind == Kind::Link && shape.navigation != Navigation::Plain {
            counts.check(
                "navigate",
                live,
                send(engine, target, native(NativeEvent::Navigate, "/sheet")),
                case,
            );
        }
        #[cfg(exact_canvas_field_events)]
        if field {
            for (door, kind) in [
                ("focus callback", NativeEvent::Focus),
                ("blur callback", NativeEvent::Blur),
            ] {
                counts.check(door, live, send(engine, target, native(kind, "")), case);
            }
        }
        if site.kind == Kind::Scroll {
            let mut record = Observation::new(
                held.header.session,
                target.revision,
                held.header.generation,
                target.node,
                target.generation,
                1,
                Observed::Scroll as u32,
                Phase::Changed as u32,
            );
            let offset = (repeat * 10).to_string().into_bytes();
            record.value_count = offset.len() as u32;
            counts.check(
                "observed scroll",
                live,
                post(
                    engine,
                    Event::Observed {
                        record,
                        value: offset,
                    },
                ),
                case,
            );
            counts.check(
                "posted scroll",
                !shape.inert(i, after),
                post(
                    engine,
                    Event::Scroll {
                        node: site.node,
                        motion: ScrollMotion::Offset((repeat * 10 + 1) as f64),
                        position: None,
                    },
                ),
                case,
            );
        }
        let image = images.producer.snapshot();
        let image_target = Target::new(image.header.revision, target.node, target.generation);
        counts.check(
            "image companion",
            (press || field || (site.kind == Kind::Link && shape.navigation != Navigation::Plain))
                && live,
            images.target(engine, image_target),
            case,
        );
        if field {
            for (name, companion, kind, value) in [
                ("key", "image key", NativeEvent::Key, "a"),
                ("hover", "image hover", NativeEvent::HoverEnter, ""),
                (
                    "hover leave",
                    "image hover leave",
                    NativeEvent::HoverLeave,
                    "",
                ),
            ] {
                let event = |target| Event::Native {
                    target,
                    kind,
                    request: 0,
                    value: value.into(),
                };
                counts.check(name, live, send(engine, target, event(target)), case);
                let identity = engine.shown_identity();
                let verdict =
                    images.dispatch_shown(engine, identity, image_target, event(image_target));
                counts.check(companion, live, verdict == Verdict::Accepted, case);
            }
            counts.check(
                "submit",
                live,
                send(engine, target, Event::Submit { target }),
                case,
            );
            let identity = engine.shown_identity();
            let verdict = images.dispatch_shown(
                engine,
                identity,
                image_target,
                Event::Submit {
                    target: image_target,
                },
            );
            counts.check("image submit", live, verdict == Verdict::Accepted, case);
            let mut record = Observation::new(
                held.header.session,
                target.revision,
                held.header.generation,
                target.node,
                target.generation,
                1,
                Observed::Value as u32,
                Phase::Completed as u32,
            );
            record.value_count = 1;
            let actual = post(
                engine,
                Event::Observed {
                    record,
                    value: vec![b'x'],
                },
            );
            counts.check("completed value", live, actual, case);
        }
    }
}

fn post(engine: &mut Captured, input: Event) -> bool {
    assert_eq!(engine.post(input), Verdict::Queued);
    engine.run() == Verdict::Accepted
}

fn held_doors(shape: &Shape, snap: &Snapshot, focus: &Applied, mask: u64, counts: &mut Counts) {
    let order = snap.reading_order();
    let visiting = snap.reading_order_visiting(|| {});
    let expected_order: Vec<_> = shape
        .preorder
        .iter()
        .copied()
        .filter_map(|i| {
            let site = &shape.sites[i];
            (site.kind != Kind::Inline && !shape.inert(i, mask)).then_some(site.node)
        })
        .collect();
    for (name, order) in [
        ("preorder sequence", &order),
        ("visiting sequence", &visiting),
    ] {
        let actual = order
            .iter()
            .copied()
            .filter(|node| shape.sites.iter().any(|s| s.node == *node));
        counts.check(
            name,
            true,
            actual.eq(expected_order.iter().copied()),
            || format!("{:?} mask={mask:#x}", shape.navigation),
        );
    }
    let paint = exact_painted::read(snap).unwrap().display;
    for (i, site) in shape.nodes() {
        let eligible = !shape.inert(i, mask);
        let case = || format!("{:?} site={i} mask={mask:#x}", shape.navigation);
        let inline = site.kind == Kind::Inline;
        counts.check(
            "preorder",
            eligible && !inline,
            order.contains(&site.node),
            case,
        );
        counts.check(
            "preorder visiting",
            eligible && !inline,
            visiting.contains(&site.node),
            case,
        );
        let Some(item) = snap.item(site.node) else {
            assert!(inline);
            continue;
        };
        let target = Target::new(snap.header.revision, site.node, item.node.generation);
        let takes = matches!(site.kind, Kind::Field | Kind::Button | Kind::Tab)
            || (site.kind == Kind::Link && shape.navigation != Navigation::Plain);
        counts.check("snapshot inert", !eligible, snap.inert(site.node), case);
        counts.check(
            "held resolve",
            takes && eligible,
            snap.resolve(&target).is_ok(),
            case,
        );
        if takes {
            let (x, y, w, h) = snap.window_frame(site.node).unwrap();
            counts.check(
                "coordinate hit",
                eligible,
                snap.hit(x + w / 2., y + h / 2., &|_| (0., 0.)) == Some(site.node),
                case,
            );
        }
        counts.check(
            "painted display",
            !shape.covers(i),
            paint.iter().any(|d| d.node == site.node),
            case,
        );
        if site.kind == Kind::Paragraph {
            let expected: String = [(i + 1, "public"), (i + 2, "private")]
                .into_iter()
                .filter(|&(child, _)| !shape.inert(child, mask))
                .map(|(_, text)| text)
                .collect();
            if eligible {
                counts.check(
                    "inline_run_accessible_text",
                    true,
                    snap.name(site.node).unwrap_or_default() == expected,
                    case,
                );
            }
            assert_eq!(snap.row::<Text>(site.node).unwrap().1, "publicprivate");
        }
    }
    let eligible = |i| !shape.inert(i, mask) && shape.ancestors(i).any(|at| at == shape.scope);
    let candidates: Vec<_> = shape
        .nodes()
        .filter(|&(i, site)| {
            eligible(i)
                && (matches!(site.kind, Kind::Field | Kind::Button)
                    || (site.kind == Kind::Link && shape.navigation != Navigation::Plain)
                    || (site.kind == Kind::Tab
                        && (shape.sites[i - 1].kind == Kind::Group || !eligible(i - 1))))
        })
        .map(|(_, site)| snap.item(site.node).unwrap().node.key())
        .collect();
    for (name, query, key) in [
        ("focus first", Query::First, candidates.first()),
        ("focus last", Query::Last, candidates.last()),
    ] {
        let actual = find(focus, query, |_| true).unwrap();
        counts.check(
            name,
            true,
            actual == key.copied().map(FocusTarget::Mounted),
            || {
                format!(
                    "scope={}, mask={mask:#x}, expected={key:?} actual={actual:?}",
                    shape.scope
                )
            },
        );
    }
    for (i, site) in shape.nodes().filter(|(_, site)| site.kind == Kind::Tab) {
        let node = snap.item(site.node).unwrap().node;
        let source = Target::new(snap.header.revision, site.node, node.generation);
        // The shown input door admits the source before focus offers a destination.
        let actual = snap.resolve(&source).ok().and_then(|_| {
            find(focus, Query::Home(node.key()), |_| true)
                .ok()
                .flatten()
        });
        let expected = eligible(i).then(|| {
            let (_, first) = shape
                .nodes()
                .find(|&(index, other)| {
                    other.parent == site.parent && other.kind == Kind::Tab && eligible(index)
                })
                .unwrap();
            FocusTarget::Mounted(snap.item(first.node).unwrap().node.key())
        });
        counts.check("composite member", true, actual == expected, || {
            format!("site={i} mask={mask:#x} expected={expected:?} actual={actual:?}")
        });
    }
}

fn authored_masks(nodes: usize) -> Vec<u64> {
    const STATES: usize = 512;

    fn choose(masks: &mut Vec<u64>, nodes: usize, from: usize, left: usize, mask: u64) {
        if left == 0 {
            masks.push(mask);
            return;
        }
        for site in from..=nodes - left {
            choose(masks, nodes, site + 1, left - 1, mask | (1 << site));
            if masks.len() == STATES {
                break;
            }
        }
    }

    let mut masks = vec![0];
    for flags in 1..=4 {
        choose(&mut masks, nodes, 0, flags, 0);
        if masks.len() == STATES {
            break;
        }
    }
    let distinct: std::collections::BTreeSet<_> = masks.iter().copied().collect();
    assert_eq!((masks.len(), distinct.len()), (STATES, STATES));
    masks.rotate_left(1);
    masks
}

#[test]
fn generated_authored_inert_comparison() {
    let mut counts = Counts::default();
    for navigation in [
        Navigation::Plain,
        Navigation::Page,
        Navigation::Push,
        Navigation::GuardedPush,
        Navigation::Sheet,
        Navigation::NestedSheets,
        Navigation::CoverNestedSheets,
    ] {
        let (mut engine, shape) = fixture(navigation);
        let mut snap = Snapshot::default();
        let mut focus = Applied::default();
        let mut publisher = Publisher::new(7, 1).unwrap();
        let mut images = ImageScene::new(7).unwrap();
        let (mut before, mut set_seen, mut clear_seen) = (0, 0, 0);
        for (step, after) in authored_masks(shape.sites.len()).into_iter().enumerate() {
            set_seen |= !before & after;
            clear_seen |= before & !after;
            let revision = engine.take_revision().unwrap();
            if let Some(revision) = &revision {
                snap.apply(revision).unwrap();
                counts.flights += 1;
            }
            if navigation == Navigation::GuardedPush && step == 0 {
                let entries = snap.entries();
                let [(covered, _), (top, _)] = entries.as_slice() else {
                    panic!("the guarded push must publish exactly two entries");
                };
                assert_eq!(covered.node, shape.sites[shape.covered.unwrap()].node);
                assert!(covered.back_guarded() && snap.inert(covered.node));
                assert_eq!(top.node, shape.sites[shape.scope].node);
                assert!(!top.back_guarded());
            }
            assert_eq!(
                snap.tables(),
                engine.walk().unwrap().unwrap(),
                "cold at {navigation:?}:{step}"
            );
            images.take(&mut engine).unwrap();
            let publication = engine
                .image_read(|kernel, _, _| {
                    publisher.publish(kernel, &engine.scene_facts()).unwrap()
                })
                .unwrap();
            if let Some(publication) = &publication {
                focus.apply(publication).unwrap();
            }
            held_doors(&shape, &snap, &focus, before, &mut counts);
            set(&mut engine, &shape, before, after);
            if revision.is_some() {
                assert!(engine.take_revision().unwrap().is_none());
            }
            for repeat in 1..=2 {
                probe(
                    &mut engine,
                    &images,
                    &shape,
                    &snap,
                    before,
                    after,
                    &mut counts,
                    repeat,
                );
            }
            let h = snap.header;
            assert_eq!(
                engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
                Verdict::Accepted
            );
            let h = images.producer.snapshot().header;
            assert_eq!(
                images.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
                Verdict::Accepted
            );
            if let Some(publication) = publication {
                let h = publication.scene.header;
                publisher
                    .acknowledge(&exact_scene::Acknowledgement::new(
                        h.session,
                        h.revision,
                        h.generation,
                    ))
                    .unwrap();
            }
            before = after;
            counts.states += 1;
        }
        let all = (1 << shape.sites.len()) - 1;
        assert_eq!((set_seen, clear_seen), (all, all));
    }
    scroll_transitions::compare(&mut counts);
    let mut errors = 0;
    eprintln!(
        "{} generated states, {} with a commit during a held flight",
        counts.states, counts.flights
    );
    for (name, (asked, admitted, mismatches, first)) in counts.doors {
        eprintln!("{name}: {asked} comparisons, {admitted} affirmative, {mismatches} disagreements {first}");
        if name == "inline_run_accessible_text" {
            assert_ne!(
                mismatches, 0,
                "remove the awaited inline_run_accessible_text entry"
            );
        } else if scroll_transitions::is_transition(name) {
            assert!(asked >= 6, "{name}: too few transition comparisons");
            errors += mismatches;
        } else {
            assert!(
                asked >= 2_000 && admitted >= 1_000,
                "{name}: too few accepted comparisons"
            );
            errors += mismatches;
        }
    }
    assert!(counts.states >= 3_000 && counts.flights >= 1_500);
    assert_eq!(errors, 0, "authored inert door disagreements");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_live_inertness_disagrees_at_its_own_door() {
    use exact_engine_host::{Host, RECEIPTS};
    use exact_scene::Facts;

    for (seed, variant, expected) in [
        (Facts::IGNORE_AUTHORED_INERT, Navigation::Page, false),
        (Facts::INHERIT_THROUGH_SHEET, Navigation::Sheet, true),
        (Facts::CUT_AT_PUSH, Navigation::Push, false),
    ] {
        let (mut engine, shape) = fixture(variant);
        engine.take_revision().unwrap().unwrap();
        let mut host = Host::publishing(7, RECEIPTS).unwrap();
        let (i, _) = shape
            .nodes()
            .find(|&(i, site)| {
                site.kind == Kind::Button && shape.ancestors(i).any(|at| at == shape.scope)
            })
            .unwrap();
        let node = shape.sites[i].node;
        let target = engine
            .image_read(|kernel, _, _| {
                let r = host.next(kernel, &engine.scene_facts()).unwrap().unwrap();
                Target::new(
                    r.header.revision,
                    node,
                    kernel.node(node).unwrap().key.generation,
                )
            })
            .unwrap();
        let after = 1;
        set(&mut engine, &shape, 0, after);
        engine
            .image_read(|kernel, _, _| {
                let facts = engine.scene_facts();
                host.retain_with(kernel, &facts);
                let press = |facts: &Facts| {
                    host.shown(
                        target.revision,
                        target.generation,
                        Event::Press { node },
                        kernel,
                        facts,
                    )
                    .is_ok()
                };
                let reference = !shape.inert(i, 0) && !shape.inert(i, after);
                assert_eq!(reference, expected, "{seed:?} fixture");
                assert_eq!(press(&facts), reference, "{seed:?} control");
                let seeded = Facts {
                    input_seed: seed,
                    ..facts
                };
                let observed = press(&seeded);
                eprintln!("{seed:?}: live shown press expected {reference}, seeded {observed}");
                assert_ne!(
                    observed, reference,
                    "{seed:?} escaped the live shown press comparison"
                );
            })
            .unwrap();
    }
}

#[test]
fn refusing_an_inert_batch_and_a_publication_preserves_the_last_accepted_gate() {
    let (mut engine, shape) = fixture(Navigation::Sheet);
    let first = engine.take_revision().unwrap().unwrap();
    let h = first.header;
    let sheet = shape.scope;
    let (i, button) = shape
        .nodes()
        .find(|&(i, site)| site.kind == Kind::Button && shape.ancestors(i).any(|at| at == sheet))
        .unwrap();
    let generation = first
        .nodes
        .iter()
        .find(|n| n.node == button.node)
        .unwrap()
        .generation;
    let target = Target::new(h.revision, button.node, generation);
    let epoch = engine.image_read(|kernel, _, _| kernel.epoch()).unwrap();
    let cause = Cause::Event(Event::Press { node: 0 });
    let verdict = engine.image_turn(cause, |kernel| {
        let batch = [
            Op::SetProp {
                id: shape.sites[sheet].node,
                prop: PropId::Inert,
                value: true.into(),
            },
            Op::AttachRoot { id: u32::MAX },
        ];
        assert!(kernel.apply(0, epoch + 1, &batch).is_err());
        Verdict::CommitRefused
    });
    assert_eq!(verdict, Verdict::CommitRefused);
    assert_eq!(engine.image_read(|k, _, _| k.epoch()), Some(epoch));
    assert!(!shape.inert(i, 0));
    assert!(send(
        &mut engine,
        target,
        Event::Press { node: target.node }
    ));
    assert!(engine.take_revision().unwrap().is_none());

    let mark = 1 << sheet;
    set(&mut engine, &shape, 0, mark);
    assert!(shape.inert(i, mark));
    assert!(!send(
        &mut engine,
        target,
        Event::Press { node: target.node }
    ));
    assert_eq!(
        engine.refuse(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    let latest = engine.take_revision().unwrap().unwrap();
    assert_eq!(latest.header.whole, 1);
    let mut held = Snapshot::default();
    held.apply(&latest).unwrap();
    assert!(held.inert(button.node));
}

#[test]
fn closing_a_retained_sheet_restores_inert_inheritance() {
    let (mut engine, mut shape) = fixture(Navigation::Sheet);
    let (sheet, _) = shape.entries.pop().unwrap();
    let outlet = shape.sites[sheet].parent.unwrap();
    let mask = 1 << outlet;
    set(&mut engine, &shape, 0, mask);
    assert!(post(&mut engine, Event::Back));
    let mut snap = Snapshot::default();
    let mut check = |engine: &mut Captured, shape: &Shape| {
        let revision = engine.take_revision().unwrap().unwrap();
        snap.apply(&revision).unwrap();
        let mut fresh = exact_scene::Producer::new(7, 1).unwrap();
        fresh.walked(engine.walk().unwrap().unwrap()).unwrap();
        for (i, site) in shape.nodes().filter(|(_, site)| site.kind != Kind::Inline) {
            let expected = shape.inert(i, mask);
            assert!(
                snap.item(site.node).is_some(),
                "sheet content remains mounted"
            );
            assert_eq!(
                fresh.snapshot().inert(site.node),
                expected,
                "cold modal at site {i}"
            );
            assert_eq!(
                snap.inert(site.node),
                expected,
                "retained modal at site {i}"
            );
        }
        let h = revision.header;
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
            Verdict::Accepted,
        );
    };
    check(&mut engine, &shape);
    let Ok(Answered::Node(Some(driver))) = engine.sync(Question::Find {
        test_id: "open-sheet".into(),
    }) else {
        panic!("missing sheet driver")
    };
    assert!(post(&mut engine, Event::Press { node: driver }));
    let visit = engine.scene_facts().visits.last().unwrap().0;
    commit(
        &mut engine,
        &[Op::SetProp {
            id: shape.sites[sheet].node,
            prop: PropId::NavigationKey,
            value: visit.to_string().into(),
        }],
    );
    shape.entries.push((sheet, true));
    check(&mut engine, &shape);
    assert!(post(&mut engine, Event::Back));
    shape.entries.pop();
    check(&mut engine, &shape);
}

#[path = "authored_inert_comparison/awaited.rs"]
mod awaited;

#[path = "authored_inert_comparison/scroll_transitions.rs"]
mod scroll_transitions;
