//! A hit is bounded by every ancestor's ClipRect (LLP 1172.023.000 R16: "`ClipRect` clips
//! descendants, not the owner's own paint or siblings"). The product places each node by its
//! window rectangle and answers each case from that geometry alone, then asks the reader.
//! The rectangle is "in the owner's local coordinates" (R1), and "a scroller's ClipRect stays
//! in its own box while its content moves" (R15): an ancestor's offset moves it, the owner's
//! own does not.
use exact_scene::*;

type Rect = (f32, f32, f32, f32);
/// A reader under test: the topmost node that takes input at a point, given live offsets.
type Reader = fn(&Snapshot, (f32, f32), &dyn Fn(u32) -> (f32, f32)) -> Option<u32>;

fn within(r: Rect, p: (f32, f32)) -> bool {
    p.0 >= r.0 && p.0 < r.0 + r.2 && p.1 >= r.1 && p.1 < r.1 + r.3
}

/// A node as the product places it: in window coordinates, after every live offset.
#[derive(Clone, Copy)]
struct Placed {
    id: u32,
    parent: Option<usize>,
    rect: Rect,
    clip: Option<Rect>,
    scroll: Option<(f32, f32)>,
    takes: bool,
}

/// One case: the nodes in preorder, the point, and its name.
struct Case(Vec<Placed>, (f32, f32), String);

impl Case {
    /// R16 and the hit rule of R8 stated over the placed geometry: the last node in preorder
    /// (so the topmost) that takes input, holds the point, and every strict ancestor of
    /// which with a clip holds the point inside that clip.
    fn expected(&self) -> Option<u32> {
        let clipped_out = |mut at: Option<usize>| {
            while let Some(a) = at {
                if self.0[a].clip.is_some_and(|c| !within(c, self.1)) {
                    return true;
                }
                at = self.0[a].parent;
            }
            false
        };
        let hit = |n: &&Placed| n.takes && within(n.rect, self.1) && !clipped_out(n.parent);
        self.0.iter().rev().find(hit).map(|n| n.id)
    }

    /// The scene tables for the placed nodes: frames relative to the parent's content
    /// space, ClipRect relative to the owner's own box.
    fn tables(&self) -> Tables {
        let mut t = Tables { roots: vec![self.0[0].id], ..Tables::default() };
        for (i, p) in self.0.iter().enumerate() {
            let (px, py) = p.parent.map_or((0., 0.), |q| {
                let (q, s) = (&self.0[q], self.0[q].scroll.unwrap_or_default());
                (q.rect.0 - s.0, q.rect.1 - s.1)
            });
            let kind = if p.scroll.is_some() { Kind::Scroll } else { Kind::Box };
            let flags = kind.flags() | if p.takes { flag::PRESSABLE } else { 0 };
            let children = self.0.iter().filter(|c| c.parent == Some(i)).map(|c| c.id).collect();
            let (x, y, width, height) = (p.rect.0 - px, p.rect.1 - py, p.rect.2, p.rect.3);
            let node = Node {
                node: p.id,
                generation: 1,
                kind: kind as u32,
                flags,
                x,
                y,
                width,
                height,
                ..Node::default()
            };
            t.items.push(Item { node, children });
            if let Some(c) = p.clip {
                let row = ClipRect::new(p.id, c.0 - p.rect.0, c.1 - p.rect.1, c.2, c.3);
                t.sides.clips.insert(u64::from(p.id), (row, String::new()));
            }
        }
        t
    }

    fn ask(&self, reader: Reader) -> Option<u32> {
        let revision = Producer::new(1, 1).unwrap().next(self.tables()).unwrap().unwrap();
        let mut scene = Snapshot::default();
        scene.apply(&revision).unwrap();
        let offsets: Vec<_> = self.0.iter().filter_map(|p| Some((p.id, p.scroll?))).collect();
        let offset = |id| offsets.iter().find(|o| o.0 == id).map_or((0., 0.), |o| o.1);
        reader(&scene, self.1, &offset)
    }
}

/// Clip ancestry × the ancestor's motion × which nodes take input × the point: 240 cases.
/// Every node lies inside each scrolling ancestor's frame, so R3's scroller frame never
/// decides a case here; only clips do.
fn product() -> Vec<Case> {
    let (g_clip, p_clip): (Rect, Rect) = ((90., 130., 110., 200.), (140., 150., 100., 80.));
    let mut cases = vec![];
    for (ancestry, g_clips, p_clips) in [
        ("none", false, false),
        ("parent", false, true),
        ("grandparent", true, false),
        ("nested", true, true),
    ] {
        for motion in ["still", "translated", "scrolled", "owner-scrolls"] {
            for asked in ["target", "owner", "sibling"] {
                let owner = if g_clips && !p_clips { 3 } else { 4 };
                let m_rect = if motion == "translated" {
                    (30., 20., 370., 380.)
                } else {
                    (0., 0., 400., 400.)
                };
                let mut nodes = vec![
                    Placed {
                        id: 1,
                        parent: None,
                        rect: (0., 0., 400., 400.),
                        clip: None,
                        scroll: None,
                        takes: false,
                    },
                    Placed {
                        id: 2,
                        parent: Some(0),
                        rect: m_rect,
                        clip: None,
                        scroll: (motion == "scrolled").then_some((7., 50.)),
                        takes: false,
                    },
                    Placed {
                        id: 3,
                        parent: Some(1),
                        rect: (60., 60., 280., 280.),
                        clip: g_clips.then_some(g_clip),
                        scroll: None,
                        takes: false,
                    },
                    Placed {
                        id: 4,
                        parent: Some(2),
                        rect: (100., 100., 200., 200.),
                        clip: p_clips.then_some(p_clip),
                        scroll: None,
                        takes: false,
                    },
                    Placed {
                        id: 5,
                        parent: Some(3),
                        rect: (120., 120., 160., 160.),
                        clip: None,
                        scroll: None,
                        takes: true,
                    },
                ];
                let o = nodes.iter().position(|n| n.id == owner).unwrap();
                nodes[o].scroll = (motion == "owner-scrolls").then_some((3., 40.));
                nodes[o].takes = asked == "owner";
                if asked == "sibling" {
                    // Beneath the owner in paint order, overlapping its clipped content.
                    let sibling = Placed {
                        id: 6,
                        parent: nodes[o].parent,
                        rect: (205., 100., 135., 200.),
                        clip: None,
                        scroll: None,
                        takes: true,
                    };
                    nodes.insert(o, sibling);
                    nodes
                        .iter_mut()
                        .skip(o + 1)
                        .for_each(|n| n.parent = n.parent.map(|p| p + usize::from(p >= o)));
                }
                // The intersected clip, else the target's box.
                let e = match (g_clips, p_clips) {
                    (true, true) => (140., 150., 60., 80.),
                    (true, false) => g_clip,
                    (false, true) => p_clip,
                    (false, false) => (120., 120., 160., 160.),
                };
                let centre = (e.0 + e.2 / 2., e.1 + e.3 / 2.);
                let points = [
                    ("inside", centre),
                    (
                        "node-outside-clip",
                        if g_clips && p_clips { (220., 190.) } else { (260., 190.) },
                    ),
                    ("on-top-edge", (centre.0, e.1)),
                    ("on-right-edge", (e.0 + e.2, centre.1)),
                    ("outside-both", (110., 110.)),
                ];
                for (point, at) in points {
                    let name = format!("{ancestry}/{motion}/{asked}/{point} at {at:?}");
                    cases.push(Case(nodes.clone(), at, name));
                }
            }
        }
    }
    cases
}

/// Every case the reader answers differently from R16.
fn refusals(reader: Reader) -> Vec<String> {
    let cases = product();
    let wrong =
        cases.iter().map(|c| (c, c.ask(reader), c.expected())).filter(|(_, got, want)| got != want);
    wrong.map(|(c, got, want)| format!("{}: reader {got:?}, R16 {want:?}", c.2)).collect()
}

#[test]
fn a_hit_is_bounded_by_every_ancestors_clip() {
    assert_eq!(product().len(), 240);
    let failures = refusals(|s, (x, y), offset| s.hit(x, y, offset));
    assert!(failures.is_empty(), "{} of 240 cases:\n{}", failures.len(), failures.join("\n"));
}

/// A reader that differs from R16 in one behaviour, each a seed the product must refuse.
#[derive(Clone, Copy, PartialEq)]
enum Mutant {
    None,
    IgnoresClips,
    ClipsTheOwner,
    ClipsSiblings,
    NearestOnly,
}

fn mutant(
    s: &Snapshot,
    m: Mutant,
    at: (f32, f32),
    offset: &dyn Fn(u32) -> (f32, f32),
) -> Option<u32> {
    let roots = s.tables().roots;
    roots.iter().rev().find_map(|&r| walk(s, m, r, (0., 0.), &[], at, offset))
}

fn walk(
    s: &Snapshot,
    m: Mutant,
    id: u32,
    origin: (f32, f32),
    clips: &[Rect],
    at: (f32, f32),
    offset: &dyn Fn(u32) -> (f32, f32),
) -> Option<u32> {
    let item = s.item(id)?;
    let n = item.node;
    let o = (origin.0 + n.x, origin.1 + n.y);
    let own = s.row::<ClipRect>(id).map(|(r, _)| (o.0 + r.x, o.1 + r.y, r.width, r.height));
    let mut inner = clips.to_vec();
    match (m, own) {
        (Mutant::IgnoresClips, _) | (_, None) => {}
        (Mutant::NearestOnly, Some(c)) => inner = vec![c],
        (_, Some(c)) => inner.push(c),
    }
    let scrolls = n.flags & flag::SCROLLS != 0;
    if !scrolls || within((o.0, o.1, n.width, n.height), at) {
        let (sx, sy) = if scrolls { offset(id) } else { (0., 0.) };
        for &c in item.children.iter().rev() {
            let mut theirs = inner.clone();
            if m == Mutant::ClipsSiblings {
                // Each sibling's clip, at the sibling's own box in this content space.
                theirs.extend(item.children.iter().filter(|&&b| b != c).filter_map(|&b| {
                    let (b, (r, _)) = (s.item(b)?.node, s.row::<ClipRect>(b)?);
                    Some((o.0 - sx + b.x + r.x, o.1 - sy + b.y + r.y, r.width, r.height))
                }));
            }
            if let Some(hit) = walk(s, m, c, (o.0 - sx, o.1 - sy), &theirs, at, offset) {
                return Some(hit);
            }
        }
    }
    let mine = if m == Mutant::ClipsTheOwner { inner } else { clips.to_vec() };
    let takes = s.takes_input(id);
    (takes && within((o.0, o.1, n.width, n.height), at) && mine.iter().all(|&c| within(c, at)))
        .then_some(id)
}

#[test]
fn seeded_clip_readers_are_refused() {
    let readers: [(Mutant, Reader); 5] = [
        (Mutant::None, |s, p, o| mutant(s, Mutant::None, p, o)),
        (Mutant::IgnoresClips, |s, p, o| mutant(s, Mutant::IgnoresClips, p, o)),
        (Mutant::ClipsTheOwner, |s, p, o| mutant(s, Mutant::ClipsTheOwner, p, o)),
        (Mutant::ClipsSiblings, |s, p, o| mutant(s, Mutant::ClipsSiblings, p, o)),
        (Mutant::NearestOnly, |s, p, o| mutant(s, Mutant::NearestOnly, p, o)),
    ];
    for (name, (m, reader)) in
        ["unmutated", "ignores clips", "clips the owner", "clips siblings", "nearest clip only"]
            .iter()
            .zip(readers)
    {
        let failures = refusals(reader);
        println!("{name}: {} of 240 refused; first: {:?}", failures.len(), failures.first());
        assert_eq!(failures.is_empty(), m == Mutant::None, "{name}: {failures:#?}");
    }
}

#[test]
fn visible_scroll_without_clip_rect_hits_overflowing_child() {
    use exact_core_engine::{CoreEngine, HostInputs};
    use exact_engine_api::{Engine, Measurement, Metrics, StyledPlatform, Viewport};
    use exact_kernel::Offer;

    struct Mono;
    impl StyledPlatform for Mono {
        fn measure(&self, r: &Measurement<'_>) -> Metrics {
            let size = r.runs.first().map_or(16., |run| run.style.font_size);
            Metrics::new(40., size * 1.25, size * 0.75)
        }
    }

    for (overflow, expected_hit) in [("visible", true), ("scroll", false)] {
        let source = format!(
            "component Open\n  action act\n    let x = 1\n  view\n    scroll width=100 height=50 overflow=\"{overflow}\" testId=\"scroller\"\n      button press=act width=200 height=100 flex-shrink=0 testId=\"wide\"\n        text \"Wide\"\n"
        );
        let plan = contract::compile(&source).unwrap();
        let mut engine = CoreEngine::new(
            plan,
            1,
            HostInputs {
                viewport: Viewport { width: 300., height: 300., font: 16. },
                platform: Box::new(Mono),
                column: exact_kernel::style::metrics::column(),
            },
        )
        .unwrap();
        engine.open("/").unwrap();
        let mut kernel = engine.style_snapshot().unwrap().into_kernel();
        for root in kernel.roots() {
            kernel.compute_layout(root, Offer::definite(300., 300.)).unwrap();
        }
        let scroller =
            kernel.node_by_key(kernel.find_first_by_test_id("scroller").unwrap()).unwrap().id;
        let button = kernel.node_by_key(kernel.find_first_by_test_id("wide").unwrap()).unwrap().id;
        let rev =
            Producer::new(1, 1).unwrap().publish(&kernel, &Facts::default()).unwrap().unwrap();
        let mut snapshot = Snapshot::default();
        snapshot.apply(&rev).unwrap();

        assert_eq!(snapshot.row::<ClipRect>(scroller).is_none(), expected_hit);
        assert_eq!(snapshot.scroll_clip(button).is_none(), expected_hit);
        let want = expected_hit.then_some(button);
        assert_eq!(snapshot.hit(150., 75., &|_| (0., 0.)), want);
        let offset = |id| if id == scroller { (20., 10.) } else { (0., 0.) };
        assert_eq!(snapshot.hit(130., 65., &offset), want);
    }
}
