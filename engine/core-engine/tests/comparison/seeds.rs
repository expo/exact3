//! The classifier's seeds.
use super::*;

/// Two fields in one view, which both take input.
fn two_fields() -> Plan {
    without_styles(
        contract::compile(
            r#"routes nav
  home "/"
component App
  state a = "a"
  action edit(value: string)
    a = value
  view
    view navigationBack="back"
      view navigationKey=`${top(nav).id}`
        input value=a input=edit aria-label="first" testId="a"
        input value="b" aria-label="second" testId="b"
"#,
        )
        .unwrap(),
    )
}

/// Each seed mutates one host's observation of a real pair before classification; the
/// classifier names the field and classes the run `other`.
#[test]
fn seeded_classifier_refuses_each_difference() {
    let plan = two_fields();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let (a, b) = (core.engine.open("/"), interim.engine.open("/"));
    assert_eq!(a.map_err(|e| e.reason), b.map_err(|e| e.reason));
    let mut published = [false; 2];
    for (seen, host_receipt) in published
        .iter_mut()
        .zip([core.receive(), interim.receive()])
    {
        *seen = host_receipt == Ok(Some(Verdict::Accepted));
    }
    assert_eq!(published, [true, true]);
    let fresh = |core: &mut Host<CoreEngine>, interim: &mut Host<Interim>| {
        let (mut a, mut b) = (observe(core, true), observe(interim, true));
        a.handlers = probe(|| hosts(&plan, false).ok().map(|h| h.0));
        b.handlers = probe(|| hosts(&plan, false).ok().map(|h| h.1));
        (a, b)
    };
    let (control, reference) = fresh(&mut core, &mut interim);
    let unmodified = classify::classify(&control, &reference);
    assert_eq!(unmodified.other, None, "the pair agrees before a seed");
    assert!(control.finds.contains_key("a") && control.finds.contains_key("b"));
    assert_eq!(control.controls.len(), 2, "both fields take input");
    // Start with the same observed frame in both hosts and alter only its x coordinate:
    // both neighbours of an off-grid coordinate, distinct grid points, and an off-grid core.
    assert!(control.scene.measured() >= 2);
    for (a, b, changed_text, want) in [
        (1., 1. + 0.25 / 64., false, 1),
        (1. + 1. / 64., 1. + 0.25 / 64., false, 1),
        (1., 1. + 1. / 64., false, 2),
        (1., 1. + 2. / 64., false, 2),
        (10., 11., false, 2),
        (1. + 0.5 / 64., 1. + 1.5 / 64., false, 2),
        (1., 1. + 1. / 64., true, 2),
    ] {
        let (mut core, mut interim) = fresh(&mut core, &mut interim);
        let key = core
            .scene
            .geometry
            .keys()
            .find(|(_, field)| field == "x")
            .unwrap()
            .clone();
        core.scene.geometry.insert(key.clone(), a.into());
        interim.scene.geometry.insert(key, b.into());
        if changed_text {
            let field = core
                .scene
                .properties
                .keys()
                .find(|(_, field)| field == "Label")
                .unwrap()
                .clone();
            core.scene.properties.insert(field, "changed text".into());
        }
        let d = classify::classify(&core, &interim);
        let run = Run {
            geometry: d.geometry,
            summed: d.summed,
            other: d.other,
            ..Default::default()
        };
        println!(
            "coordinate seed {a} against {b}, changed text {changed_text}: {:?} {:?}",
            run.geometry, run.other
        );
        assert_eq!(
            run.class(),
            want,
            "core {a}, interim {b}, changed text {changed_text}"
        );
    }
    let mut left = core.engine.turns(0);
    let right = interim.engine.turns(0);
    assert_eq!(left, right);
    left.last_mut().unwrap().verdict = Verdict::CommitRefused;
    let mut found = classify::Difference::default();
    found.coordinate(|| "width".into(), 1., 1. + 0.25 / 64.);
    let mut run = Run {
        geometry: found.geometry.clone(),
        ..Default::default()
    };
    run.journal("changed turn", left, right, &mut found);
    assert_eq!(run.class(), 2);
    assert!(run.other.unwrap().contains("turn journal"));
    let node = |name: &str| control.finds[name].shown();
    let property = |o: &classify::Observation, node: u32, name: &str| {
        o.scene
            .properties
            .keys()
            .find(|(n, p)| *n == node && p.starts_with(name))
            .cloned()
            .unwrap_or_else(|| panic!("{name} on node {node}"))
    };
    type Seed = Box<dyn Fn(&mut classify::Observation, &classify::Observation)>;
    let seeds: Vec<(&str, &str, Seed)> = vec![
        ("label", "Label", {
            let key = property(&control, node("a"), "Label");
            Box::new(move |o, _| {
                o.scene.properties.insert(key.clone(), "seeded".into());
            })
        }),
        ("flag", "flags", {
            let key = property(&control, node("a"), "flags");
            Box::new(move |o, _| {
                let flags = o.scene.properties[&key].as_u64().unwrap();
                o.scene.properties.insert(key.clone(), (flags ^ 1).into());
            })
        }),
        ("entry", "Entry", {
            let key = property(&control, 0, "Entry");
            Box::new(move |o, _| {
                o.scene.properties.insert(key.clone(), "seeded".into());
            })
        }),
        (
            "swapped test identifiers",
            "Find",
            Box::new(|o, _| {
                let (a, b) = (o.finds["a"], o.finds["b"]);
                o.finds.insert("a".into(), b);
                o.finds.insert("b".into(), a);
            }),
        ),
        ("handler moved to a sibling", "handler probe", {
            let (a, b) = (node("a"), node("b"));
            Box::new(move |o, _| {
                let moved = o.handlers.remove(&(a, "text")).unwrap();
                let sibling = o.handlers.insert((b, "text"), moved).unwrap();
                o.handlers.insert((a, "text"), sibling);
            })
        }),
        ("a control only one host has", "control", {
            let a = node("a");
            Box::new(move |o, _| {
                o.controls.remove(&a);
            })
        }),
        (
            "one side publishing nothing",
            "publication",
            Box::new(|o, _| o.published = false),
        ),
        (
            "a node count alone",
            "node count",
            Box::new(|o, _| o.scene.count += 1),
        ),
    ];
    for (seed, field, mutate) in seeds {
        let (mut seeded, reference) = fresh(&mut core, &mut interim);
        mutate(&mut seeded, &reference);
        let found = classify::classify(&seeded, &reference);
        let other = found
            .other
            .unwrap_or_else(|| panic!("seed {seed} classed {:?}", found.geometry));
        assert!(other.contains(field), "seed {seed}: {other}");
        println!("seed {seed} refused: {other}");
    }
}

/// One host's first scene with `change` made to the revision that carries it. No node is
/// numbered before the change: the nodes are numbered as the host was given them, and a
/// change to their order is seen by their places.
fn seen<E: Engine + Deadlines>(
    mut host: Host<E>,
    change: impl Fn(&mut exact_scene::Revision, [usize; 2]),
) -> classify::Observation {
    host.engine.open("/").unwrap();
    let mut revision = host.engine.take_revision().unwrap().unwrap();
    let mut row = |name: &str| {
        let find = Question::Find {
            test_id: name.into(),
        };
        let Ok(Answered::Node(Some(node))) = host.engine.sync(find) else {
            panic!("no field {name}");
        };
        revision.nodes.iter().position(|n| n.node == node).unwrap()
    };
    let fields = [row("a"), row("b")];
    change(&mut revision, fields);
    host.apply(&revision).unwrap();
    observe(&mut host, true)
}

/// What a tap selects, seeded. Both scenes are the core's own, so they agree to the bit
/// before a seed; each seed changes the revision one host or both are given, or (the
/// first and the last) what one host answers a hit from while it publishes the scene
/// unchanged. Field `a` stands at the origin, 96 points wide, with `b` 40 points below.
#[test]
fn a_tap_that_selects_unlike_is_classed_by_the_edge_that_explains_it() {
    use exact_scene::Revision;
    let plan = two_fields();
    let host = || hosts(&plan, false).unwrap().0;
    // The two fields apart, on frames the seeds can name.
    let apart = |r: &mut Revision, [a, b]: [usize; 2], height: f32| {
        (r.nodes[a].x, r.nodes[a].y) = (0., 0.);
        (r.nodes[a].width, r.nodes[a].height) = (96., height);
        (r.nodes[b].x, r.nodes[b].y) = (0., 40.);
        (r.nodes[b].width, r.nodes[b].height) = (96., 20.);
    };
    let plain = |r: &mut Revision, fields| apart(r, fields, 20.);
    let (control, reference) = (seen(host(), plain), seen(host(), plain));
    let (a, b) = (control.finds["a"].shown(), control.finds["b"].shown());
    assert_eq!(control.controls[&a], [0., 0., 96., 20.], "field a's frame");
    assert_eq!(control.controls[&b], [0., 40., 96., 20.], "field b's frame");
    let agreed = classify::classify(&control, &reference);
    assert_eq!(agreed.every, [], "the pair agrees before a seed");
    let class = |d: &classify::Difference| {
        let run = Run {
            geometry: d.geometry.clone(),
            summed: d.summed.clone(),
            other: d.other.clone(),
            ..Default::default()
        };
        run.class()
    };
    let entries = |d: &classify::Difference, kind: &str| -> Vec<String> {
        let of_kind = d.every.iter().filter(|(k, _)| *k == kind);
        of_kind.map(|(_, detail)| detail.clone()).collect()
    };
    // Whether a tap at `at` is among the points of an entry of `kind` that ends with
    // the two selections and their reason.
    let tapped = |d: &classify::Difference, kind: &str, at: (f32, f32), ends: &str| {
        let point = format!("{at:?} ");
        entries(d, kind).iter().any(|detail| {
            let points = detail.strip_prefix("hit: at ");
            let points = points.and_then(|rest| rest.strip_suffix(&ends[1..]));
            points.is_some_and(|points| points.contains(&point))
        })
    };

    // An unrelated frame difference within the unit, and a host that answers a tap on
    // field `b` from a scene that holds it 100 points lower than the one it publishes.
    // No published edge lies about the points where the answers differ.
    let wide = |r: &mut Revision, fields: [usize; 2]| {
        plain(r, fields);
        r.nodes[fields[0]].width = 96. - 0.25 / 64.;
    };
    let lower = |r: &mut Revision, fields: [usize; 2]| {
        wide(r, fields);
        r.nodes[fields[1]].y = 140.;
    };
    let mut seeded = seen(host(), wide);
    seeded.asked = seen(host(), lower).asked;
    let d = classify::classify(&control, &seeded);
    println!(
        "seed an unexplained hit beside a unit difference: {:?}",
        d.other
    );
    assert!(
        d.geometry.as_deref().is_some_and(|g| g.contains("width")),
        "the unrelated difference is within the unit: {:?}",
        d.geometry
    );
    let unexplained =
        format!(" core selects {b}, interim 0, and no edge of either node lies between");
    assert!(
        tapped(&d, "other", (48., 50.), &unexplained) && class(&d) == 2,
        "a tap that differs beside an unrelated frame difference: {:?}",
        d.every
    );
    assert!(
        d.every
            .iter()
            .all(|(kind, detail)| *kind == "geometry" || detail.starts_with("hit: ")),
        "nothing but the hit differs past the unit: {:?}",
        d.every
    );

    // Bottom edges at 19.203125 and 19.2, which snap to one value: the strip between
    // them is asked, and the tap that selects unlike there is recorded within the unit.
    let core_edge = |r: &mut Revision, fields| apart(r, fields, 19.203125);
    let interim_edge = |r: &mut Revision, fields| apart(r, fields, 19.2);
    let d = classify::classify(&seen(host(), core_edge), &seen(host(), interim_edge));
    println!(
        "seed a strip between edges that snap alike: {:?}",
        entries(&d, "unit hit")
    );
    let strip = format!(
        " core selects {a}, interim 0, between node {a}'s bottom edges, core 19.203125 and interim 19.2, within the unit"
    );
    assert!(
        tapped(&d, "unit hit", (48., 19.201563), &strip),
        "the strip between 19.2 and 19.203125 is asked: {:?}",
        d.every
    );
    assert_eq!((class(&d), &d.other), (1, &None), "{:?}", d.every);
    assert!(
        d.hits
            .iter()
            .flat_map(|hit| &hit.at)
            .all(|at| at.1 >= 19.2 && at.1 < 19.203125),
        "every tap that differs lies in the strip: {:?}",
        d.hits
    );

    // The interval between the two positions of an edge is half-open, as a hit region
    // is: the lesser position is in it and the greater is not. Bottom edges at
    // 19.203125 and half a unit less: a point about a control is asked half a unit from
    // each edge's nearest unit, which is here the lesser position itself. The core's
    // region holds that point, the other's ends at it, and the edge explains the tap.
    let lesser = 19.203125 - 1. / 128.;
    let half_edge = |r: &mut Revision, fields| apart(r, fields, lesser);
    let d = classify::classify(&seen(host(), core_edge), &seen(host(), half_edge));
    let on_lesser = format!(
        " core selects {a}, interim 0, between node {a}'s bottom edges, core 19.203125 and interim {lesser:?}, within the unit"
    );
    assert!(
        tapped(&d, "unit hit", (48., lesser), &on_lesser),
        "a tap on the lesser position is explained: {:?}",
        d.every
    );
    assert_eq!((class(&d), &d.other), (1, &None), "{:?}", d.every);
    // At the greater position neither region holds the point, so the edge decides
    // nothing there. Field `b` is moved beside the point so that its centre, which is
    // asked, lies on the greater position, and the core's host answers a tap from a
    // taller `a` than it publishes: it selects `a` there, and no edge explains that.
    let beside = |r: &mut Revision, fields: [usize; 2], height: f32| {
        apart(r, fields, height);
        (r.nodes[fields[1]].x, r.nodes[fields[1]].y) = (48., 19.203125 - 10.);
    };
    let published = |r: &mut Revision, fields| beside(r, fields, 19.203125);
    let taller = |r: &mut Revision, fields| beside(r, fields, 30.);
    let shorter = |r: &mut Revision, fields| beside(r, fields, 19.2);
    let mut seeded = seen(host(), published);
    seeded.asked = seen(host(), taller).asked;
    let d = classify::classify(&seeded, &seen(host(), shorter));
    let on_greater =
        format!(" core selects {a}, interim 0, and no edge of either node lies between");
    let at = (48. - 1. / 128., 19.203125);
    assert!(
        tapped(&d, "other", at, &on_greater) && class(&d) == 2,
        "a tap on the greater position is explained by no edge: {:?}",
        d.every
    );
    assert!(
        tapped(&d, "unit hit", (24., 19.201563), &strip),
        "the strip below the greater position is still explained: {:?}",
        d.every
    );

    // The same edge one point lower in the core: its coordinate is out of the unit
    // class, and the tap between the two positions differs with it.
    let moved = |r: &mut Revision, fields| apart(r, fields, 20.203125);
    let d = classify::classify(&seen(host(), moved), &seen(host(), interim_edge));
    println!(
        "seed an edge moved out of its class: {:?}",
        entries(&d, "other")
    );
    let past = format!(
        "core selects {a}, interim 0, between node {a}'s bottom edges, core 20.203125 and interim 19.2, which differ"
    );
    assert!(
        entries(&d, "other")
            .iter()
            .any(|detail| detail.starts_with("hit: ") && detail.ends_with(&past)),
        "a tap between edges past the unit: {:?}",
        d.every
    );
    assert!(entries(&d, "unit hit").is_empty() && class(&d) == 2);

    // Two fields on one frame, and one scene that orders them the other way.
    let stacked = |r: &mut Revision, fields: [usize; 2]| {
        plain(r, fields);
        r.nodes[fields[1]].y = 0.;
    };
    let exchanged = |r: &mut Revision, fields: [usize; 2]| {
        stacked(r, fields);
        let ids = fields.map(|row| r.nodes[row].node);
        let at = ids.map(|id| r.children.iter().rposition(|child| *child == id).unwrap());
        r.children.swap(at[0], at[1]);
    };
    let d = classify::classify(&seen(host(), stacked), &seen(host(), exchanged));
    println!(
        "seed equal frames ordered unlike: {:?}",
        entries(&d, "other")
    );
    let ordered =
        format!(" core selects {b}, interim {a}, and no edge of either node lies between");
    assert!(
        tapped(&d, "other", (48., 10.), &ordered) && class(&d) == 2,
        "equal frames ordered unlike: {:?}",
        d.every
    );

    // A host that publishes the agreed scene and answers a tap as if the two fields had
    // exchanged frames: nothing differs but what a tap selects.
    let swapped = |r: &mut Revision, fields: [usize; 2]| {
        plain(r, fields);
        (r.nodes[fields[0]].y, r.nodes[fields[1]].y) = (40., 0.);
    };
    let mut seeded = seen(host(), plain);
    seeded.asked = seen(host(), swapped).asked;
    let d = classify::classify(&seeded, &reference);
    println!(
        "seed a host answering unlike the scene it publishes: {:?}",
        d.other
    );
    let alone = format!(" core selects {b}, interim {a}, and no edge of either node lies between");
    assert!(
        tapped(&d, "other", (48., 10.), &alone) && class(&d) == 2,
        "a host answering unlike the scene it publishes: {:?}",
        d.every
    );
    assert!(
        d.hits.len() == d.every.len() && d.hits.iter().all(|hit| hit.edge.is_none()),
        "nothing differs but what a tap selects: {:?}",
        d.every
    );
}

/// Two fields alike in every row a scene holds and unnamed for `Find`: the first takes
/// what is typed and the second holds it. They are mounted by the first publication, or
/// where `later` by a press.
fn twins(later: bool) -> Plan {
    let (state, button, indent) = if later {
        (
            "  state on = false\n  action show\n    on = true\n",
            "        button press=show testId=\"show\"\n          text \"show\"\n        if on\n",
            "  ",
        )
    } else {
        ("", "", "")
    };
    let source = format!(
        r#"routes nav
  home "/"
component App
  state a = "a"
{state}  action edit(value: string)
    a = value
  view
    view navigationBack="back"
      view navigationKey=`${{top(nav).id}}`
{button}{indent}        input value=a input=edit aria-label="field"
{indent}        input value=a aria-label="field"
"#
    );
    without_styles(contract::compile(&source).unwrap_or_else(|e| panic!("{e:?}")))
}

/// What one host holds of the turn that mounts a plan's two fields.
struct Mounted<E: Engine> {
    seen: classify::Observation,
    /// The field a tap on the frame both cover selects, as the engine numbers it.
    upper: u32,
    /// The two fields as the engine numbers them, in the order it lists them.
    fields: [u32; 2],
    /// The sites of the two, in that order.
    sites: [u32; 2],
    host: Host<E>,
}

/// One host's scene at the turn that mounts `plan`'s two fields, which are put on one
/// frame: the first publication, or the revision that follows a press on `show`. The
/// nodes are numbered by this observation alone. Where `exchange`, the revision the host
/// is given lists the two fields in the other order.
fn mounted<E: Engine + Deadlines>(mut host: Host<E>, later: bool, exchange: bool) -> Mounted<E> {
    use exact_scene::flag::EDITABLE;
    host.engine.open("/").unwrap();
    if later {
        assert_eq!(host.receive(), Ok(Some(Verdict::Accepted)));
        let node = generated::find(&mut host, "show").expect("the button that mounts them");
        let pressed = host.send(Event::Press { node });
        assert_eq!(pressed, (Verdict::Queued, Verdict::Accepted));
    }
    let mut revision = host.take().unwrap().unwrap();
    let field = |row: &usize| revision.nodes[*row].flags & EDITABLE != 0;
    let rows: Vec<usize> = (0..revision.nodes.len()).filter(field).collect();
    let [a, b] = rows[..] else {
        panic!("the turn mounts two fields: {rows:?}");
    };
    for row in [a, b] {
        let node = &mut revision.nodes[row];
        (node.x, node.y, node.width, node.height) = (0., 0., 96., 20.);
    }
    // The two as the engine lists them, which is the order the exchange turns about.
    let listed = |row: &usize| {
        let node = revision.nodes[*row].node;
        (revision.children.iter().rposition(|c| *c == node), node)
    };
    let mut listed = [listed(&a), listed(&b)];
    listed.sort();
    let [(at, one), (other, two)] = listed;
    if exchange {
        revision.children.swap(at.unwrap(), other.unwrap());
    }
    host.apply(&revision).unwrap();
    let site = |node: u32| {
        let place = host.identities.place(node);
        place.expect("the engine places its field").site
    };
    let (first, second) = (site(one), site(two));
    let upper = host.scene.hit(48., 10., &|_| (0., 0.)).expect("a field");
    Mounted {
        seen: observe(&mut host, true),
        upper,
        fields: [one, two],
        sites: [first, second],
        host,
    }
}

/// What a host types at the point both fields cover, once it has presented its scene.
fn typed<E: Engine + Deadlines>(mounted: &mut Mounted<E>) -> (Verdict, Verdict) {
    let host = &mut mounted.host;
    let h = host.scene.header;
    host.received.push(h.revision);
    let shown = Acknowledgement::new(h.session, h.revision, h.generation);
    assert_eq!(host.engine.acknowledge(shown), Verdict::Accepted);
    let (node, text) = (mounted.upper, "typed".into());
    host.send(Event::Text { node, text })
}

/// Which sibling is which (LLP 1190 C10). Siblings stand in the document's order: a later
/// sibling is above an earlier one, and a tap takes the topmost. Two fields alike in
/// every row, put on one frame, are told apart by nothing a scene holds; the engines
/// agree on them when both scenes select the field of one place in the plan at the point
/// both cover. Both do, on the first publication and at a later mount: each selects the
/// second field of the plan, which holds its value, and refuses what is typed there.
#[test]
fn both_engines_select_the_later_sibling_where_two_overlap() {
    for later in [false, true] {
        let plan = twins(later);
        let (core, interim) = hosts(&plan, false).unwrap();
        let (mut core, mut interim) = (mounted(core, later, false), mounted(interim, later, false));
        assert_eq!(core.sites, interim.sites, "the fields' sites");
        let takes = |site: u32| !plan.node(exact_plan::NodesId(site)).handlers.is_empty();
        assert_eq!(
            core.sites.map(takes),
            [true, false],
            "the sites are in the plan's order: the first field takes typing"
        );
        assert_eq!(
            (core.upper, interim.upper),
            (core.fields[1], interim.fields[1]),
            "each scene selects the plan's second field, later {later}"
        );
        let d = classify::classify(&core.seen, &interim.seen);
        let past: Vec<_> = (d.every.iter())
            .filter(|(kind, _)| *kind != "geometry")
            .collect();
        assert!(past.is_empty(), "the turn agrees, later {later}: {past:?}");
        assert!(d.placed[0] >= 2 && d.placed[1] == 0, "{:?}", d.placed);
        let refused = (Verdict::Queued, Verdict::CommitRefused);
        assert_eq!((typed(&mut core), typed(&mut interim)), (refused, refused));
        println!(
            "later {later}: both engines select the field of site {} above site {}",
            core.sites[1], core.sites[0]
        );
    }
}

/// An exchange of siblings is a difference of the turn that mounts them, whether or not
/// a row or a name tells them apart, on the first publication and at any later mount.
/// One host is given its engine's revision with the two fields listed in the other
/// order; no node is numbered before the exchange. A node's number is its first
/// appearance, so the two fields take each other's numbers: each number is then two
/// places, and the tap at the point both cover selects two nodes, named by their places.
/// Fields alike in every row differ by nothing else; fields that differ in a row differ
/// by those rows as well. The next input shows what a user would have seen: what is typed
/// at that point is refused by one engine and written by the other.
#[test]
fn siblings_exchanged_at_a_mount_differ_by_their_places() {
    for later in [false, true] {
        let plan = twins(later);
        let host = || hosts(&plan, false).unwrap().0;
        let (mut straight, mut exchanged) =
            (mounted(host(), later, false), mounted(host(), later, true));
        assert_eq!(
            (straight.upper, exchanged.upper),
            (straight.fields[1], straight.fields[0]),
            "the two scenes select different fields at one point"
        );
        let d = classify::classify(&straight.seen, &exchanged.seen);
        let name = |m: &Mounted<CoreEngine>, field: usize| m.host.identities.get(m.fields[field]);
        let (a, b) = (name(&straight, 0), name(&straight, 1));
        assert_eq!(
            (name(&exchanged, 0), name(&exchanged, 1)),
            (b, a),
            "crosswise"
        );
        let [first, second] = straight.sites;
        let places = [
            format!("place of node {a}: core site {first}, interim site {second}"),
            format!("place of node {b}: core site {second}, interim site {first}"),
        ];
        let tap = format!(
            "hit: at (48.0, 10.0) core selects {b}, interim {a}, and no edge of either node lies between"
        );
        let others: Vec<&str> = (d.every.iter())
            .filter(|(kind, _)| *kind == "other")
            .map(|(_, detail)| detail.as_str())
            .collect();
        assert_eq!(
            others[..2],
            places,
            "each number is two places, later {later}"
        );
        assert!(
            others[2..]
                .iter()
                .all(|detail| detail.starts_with("hit: at ")
                    && detail.ends_with(&tap["hit: at (48.0, 10.0)".len()..])),
            "nothing else differs, later {later}: {others:?}"
        );
        assert!(
            others[2..]
                .iter()
                .any(|detail| detail.contains("(48.0, 10.0) ")),
            "the tap at the covered point is recorded, later {later}: {others:?}"
        );
        assert_eq!(d.hits.len() + 2, d.every.len(), "{:?}", d.every);
        println!("later {later}: {} | {} | {tap}", places[0], places[1]);

        // What a user would have seen: the wrong one of the two takes the typing.
        let sent = (typed(&mut straight), typed(&mut exchanged));
        let (refused, taken) = (Verdict::CommitRefused, Verdict::Accepted);
        assert_eq!(sent, ((Verdict::Queued, refused), (Verdict::Queued, taken)));
    }

    // Fields that differ in their label, their text and their name for `Find`.
    let plan = two_fields();
    let host = || hosts(&plan, false).unwrap().0;
    let (straight, exchanged) = (mounted(host(), false, false), mounted(host(), false, true));
    let named = |o: &classify::Observation| [o.finds["a"].shown(), o.finds["b"].shown()];
    let [a, b] = named(&straight.seen);
    assert_eq!(
        named(&exchanged.seen),
        [b, a],
        "the two are numbered crosswise"
    );
    let d = classify::classify(&straight.seen, &exchanged.seen);
    let recorded = |start: &str, within: &str| {
        let named =
            |(_, detail): &(&str, String)| detail.starts_with(start) && detail.contains(within);
        d.every.iter().any(named)
    };
    let tap = format!(" core selects {b}, interim {a}, and no edge");
    assert!(
        recorded(&format!("node {a} Label: "), "")
            && recorded(&format!("place of node {a}: "), "")
            && recorded("hit: at ", "(48.0, 10.0) ")
            && recorded("hit: at ", &tap),
        "their rows, their places and the tap: {:?}",
        d.every
    );
}
