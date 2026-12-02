use super::*;
use exact_engine_interim::{Linked, Links};
struct Measured;
impl Platform for Measured {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        let count = text.chars().count() as f32;
        let w = (count * size * 0.5).min(width);
        Metrics {
            width: w,
            height: size * (count * size * 0.5 / width).ceil().max(1.),
            baseline: size * 0.8,
        }
    }
}
fn presented(session: &mut Session) -> Revision {
    let revision = session.take().unwrap();
    let h = revision.header;
    assert_eq!(
        session.engine().unwrap().acknowledge(Acknowledgement::new(
            h.session,
            h.revision,
            h.generation
        )),
        Verdict::Accepted
    );
    revision
}

fn hello(id: u64) -> Session {
    hello_at(id, 390., 700., 17.)
}

fn hello_at(id: u64, width: f32, height: f32, font: f32) -> Session {
    let plan = contract::compile("component Hello\n  view\n    text \"Hello world\"\n").unwrap();
    Session::boot::<true>(
        &plan.encode(),
        id,
        width,
        height,
        font,
        Box::new(Measured),
        registry(),
    )
    .unwrap()
}

/// The selection the generated registry starts every app with, and hello keeps.
fn registry() -> Linked {
    unsafe {
        crate::links::Registry::<exact_engine_interim::Declared>::take(
            crate::links::exact_links_create(),
        )
        .linked
    }
}

/// What a counter publishes over its boot, two presses, a resize, and a refusal's whole resend.
fn published(links: impl Into<Linked>) -> Vec<Revision> {
    let source = "component Counter\n  state count = 0\n  action increment\n    count = count + 1\n  view\n    column\n      text \"Hello world\"\n      button press=increment\n        text `${count}`\n";
    let plan = contract::compile(source).unwrap();
    let mut s = Session::boot::<true>(
        &plan.encode(),
        5,
        390.,
        700.,
        17.,
        Box::new(Measured),
        links,
    );
    let s = s.as_mut().unwrap();
    let mut out = vec![presented(s)];
    let pressable = |r: &Revision| {
        r.nodes
            .iter()
            .find(|n| n.flags & exact_scene::flag::PRESSABLE != 0)
            .map(|n| (n.node, n.generation))
    };
    let (node, generation) = pressable(&out[0]).unwrap();
    for _ in 0..2 {
        let revision = out.last().unwrap().header.revision;
        assert!(s.post(Event::Shown {
            revision,
            generation,
            input: Box::new(Event::Press { node })
        }));
        assert_eq!(s.engine().unwrap().run(), Verdict::Accepted);
        out.push(presented(s));
    }
    s.resize(60., 500., 17.).unwrap();
    let refused = s.take().unwrap_or_else(|| panic!("{}", s.error));
    let h = refused.header;
    let ack = Acknowledgement::new(h.session, h.revision, h.generation);
    assert_eq!(s.engine().unwrap().refuse(ack), Verdict::Accepted);
    out.extend([refused, presented(s)]);
    out
}

#[test]
fn the_registrys_core_selection_publishes_what_receipts_publish() {
    assert_eq!(published(registry()), published(Links::ALL));
}

#[test]
fn seeded_a_publisher_whose_revisions_differ_is_refused() {
    let seeded: exact_engine_interim::Publish = |h, kernel, facts| {
        let mut r = exact_engine_interim::RECEIPTS(h, kernel, facts)?;
        r.iter_mut()
            .flat_map(|r| r.nodes.first_mut())
            .for_each(|n| n.x += 1.);
        Ok(r)
    };
    assert_ne!(
        published(Linked(Links::CORE, seeded)),
        published(Links::ALL),
        "a differing publisher escaped"
    );
}

fn frames(revision: &Revision) -> Vec<[f32; 4]> {
    revision
        .nodes
        .iter()
        .map(|n| [n.x, n.y, n.width, n.height])
        .collect()
}

/// Whether a consumer holding `held` applies `next`.
fn follows(held: &Revision, next: &Revision) -> bool {
    let mut consumer = exact_scene::Snapshot::default();
    consumer.apply(held).is_ok() && consumer.apply(next).is_ok()
}

#[test]
fn a_resized_session_publishes_the_kernels_layout_at_the_new_viewport() {
    let mut session = hello(5);
    let first = presented(&mut session);
    session.resize(60., 500., 17.).unwrap();
    let second = presented(&mut session);
    assert!(follows(&first, &second));
    let booted = hello_at(6, 60., 500., 17.).take().unwrap();
    assert_eq!(frames(&second), frames(&booted));
    assert_ne!(frames(&second), frames(&first));
    session.resize(60., 500., 23.).unwrap();
    let third = presented(&mut session);
    let mut held = exact_scene::Snapshot::default();
    held.apply(&first).unwrap();
    held.apply(&second).unwrap();
    held.apply(&third).unwrap();
    let booted = hello_at(7, 60., 500., 23.).take().unwrap();
    assert_eq!(frames(&third), frames(&booted));
    assert_ne!(frames(&third), frames(&second));
}

#[test]
fn an_untaken_revision_is_replaced_and_still_follows_the_last_taken() {
    let mut session = hello(8);
    let first = presented(&mut session);
    session.resize(200., 500., 17.).unwrap();
    session.resize(300., 500., 17.).unwrap();
    let latest = presented(&mut session);
    assert!(follows(&first, &latest));
    assert_eq!(
        frames(&latest),
        frames(&hello_at(9, 300., 500., 17.).take().unwrap())
    );
    assert!(session.take().is_none());
}

#[test]
fn an_invalid_resize_is_refused_and_publishes_nothing() {
    let mut session = hello(10);
    presented(&mut session);
    assert!(session.resize(f32::NAN, 500., 17.).is_err());
    assert!(session.resize(300., 500., 0.).is_err());
    assert!(session.take().is_none());
    let raw = Box::into_raw(Box::new(session)).cast();
    unsafe {
        assert!(!exact_session_resize(raw, -1., 500., 17.));
        let mut len = 0;
        let error = slice::from_raw_parts(exact_session_error(raw, &mut len), len);
        assert!(std::str::from_utf8(error)
            .unwrap()
            .contains("positive finite"));
        assert!(exact_session_resize(raw, 300., 500., 17.));
        let revision = exact_session_take(raw);
        assert_eq!((*exact_revision_header(revision)).revision, 2);
        exact_revision_release(revision);
        exact_session_free(raw);
    }
}

#[test]
fn two_sessions_have_independent_owned_snapshots() {
    let mut first = hello(1);
    let mut second = hello(2);
    let snapshot = first.take().unwrap();
    assert!(first.take().is_none());
    drop(first);
    let other = second.take().unwrap();
    assert_eq!(snapshot.utf8, b"Hello world");
    assert_eq!(other.utf8, snapshot.utf8);
    assert_ne!(other.header.session, snapshot.header.session);
    assert!(second.open("exact3:///"));
    assert!(second.take().is_none());
}

#[test]
fn unknown_location_names_its_fix_and_changes_no_revision() {
    let mut session = hello(3);
    session.take();
    assert!(!session.open("exact3:///missing"));
    assert!(session.error.contains("exact3:///missing"));
    assert!(session.error.contains("open exact3:///"));
    assert!(session.take().is_none());
}

#[test]
fn invalid_boot_is_refused_before_a_scene_is_published() {
    assert!(Session::boot::<true>(
        b"bad",
        1,
        390.,
        700.,
        17.,
        Box::new(Measured),
        exact_engine_interim::Links::ALL
    )
    .is_err());
    assert!(Session::boot::<true>(
        b"bad",
        1,
        f32::NAN,
        700.,
        17.,
        Box::new(Measured),
        exact_engine_interim::Links::ALL
    )
    .is_err());
}

#[test]
fn c_revision_outlives_its_session_until_release() {
    let raw = Box::into_raw(Box::new(hello(4))).cast();
    unsafe {
        let revision = exact_session_take(raw);
        assert!(!revision.is_null());
        exact_session_free(raw);
        let header = &*exact_revision_header(revision);
        assert_eq!(header.session, 4);
        let mut count = 0;
        assert!(!exact_revision_rows(revision, Array::Nodes as u32, &mut count).is_null());
        assert_eq!(count, 1);
        let text = &*exact_revision_rows(revision, Array::Texts as u32, &mut count)
            .cast::<exact_scene::Text>();
        assert_eq!(count, 1);
        let utf8 = exact_revision_rows(revision, Array::Utf8 as u32, &mut count).cast::<u8>();
        let utf8 = utf8.add(text.text_offset as usize);
        assert_eq!(
            slice::from_raw_parts(utf8, text.text_count as usize),
            b"Hello world"
        );
        assert!(
            exact_revision_rows(revision, Array::Fonts as u32, &mut count).is_null() || count == 0
        );
        assert!(exact_revision_rows(revision, 99, &mut count).is_null() && count == 0);
        exact_revision_release(revision);
    }
}

#[test]
fn notes_fixture_carrier_delivers_without_a_swift_url() {
    assert!(fixture_case(false));
    assert!(
        !fixture_case(true),
        "the same acceptance refuses an empty list fixture"
    );
}
fn fixture_case(seed: bool) -> bool {
    let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes");
    let plan = contract::compile_path_mapped(&app.join("app.contract"))
        .unwrap()
        .0;
    let table: toml::Value = toml::from_str(include_str!("../fixtures.toml")).unwrap();
    let mut rows = serde_json::to_value(&table["reply"]).unwrap();
    for row in rows.as_array_mut().unwrap() {
        row["body"] = serde_json::json!(std::fs::read_to_string(
            app.join(row["body"].as_str().unwrap())
        )
        .unwrap());
    }
    if seed {
        rows[0]["body"] = serde_json::json!("[]");
    }
    let mut s = Session::boot::<true>(
        &plan.encode(),
        42,
        390.,
        844.,
        17.,
        Box::new(Measured),
        exact_engine_interim::Links::ALL,
    )
    .unwrap();
    let first = presented(&mut s);
    let mut held = exact_scene::Snapshot::default();
    held.apply(&first).unwrap();
    let bytes = rows.to_string();
    unsafe {
        assert!(exact_session_fixtures(
            (&mut s as *mut Session).cast(),
            bytes.as_ptr(),
            bytes.len()
        ));
    }
    let Some(list) = s.take() else { return false };
    let h = list.header;
    assert_eq!(
        s.engine()
            .unwrap()
            .acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    held.apply(&list).unwrap();
    if !held
        .tables()
        .sides
        .texts
        .values()
        .any(|(_, t)| t == "Ideas")
    {
        return false;
    }
    let Answered::Node(Some(node)) = s
        .engine()
        .unwrap()
        .sync(Question::Find {
            test_id: "row-2".into(),
        })
        .unwrap()
    else {
        panic!("row is presented")
    };
    assert!(s.post(Event::Shown {
        revision: held.header.revision,
        generation: held.item(node).unwrap().node.generation,
        input: Box::new(Event::Press { node })
    }));
    unsafe {
        assert!(exact_session_run((&mut s as *mut Session).cast()));
    }
    held.apply(&presented(&mut s)).unwrap();
    assert_eq!(s.engine().unwrap().url(), "/notes/2");
    let Answered::Node(Some(title)) = s
        .engine()
        .unwrap()
        .sync(Question::Find {
            test_id: "title".into(),
        })
        .unwrap()
    else {
        panic!("detail is presented")
    };
    assert_eq!(held.row::<exact_scene::Text>(title).unwrap().1, "Ideas");
    true
}

#[test]
fn parent_only_removal_needs_the_scene_consumer_to_cascade() {
    use exact_scene::*;
    let header = Header {
        session: 1,
        generation: 1,
        revision: 1,
        schema: SCHEMA,
        whole: 1,
        roots: 1,
        tables: 1,
        ..Header::default()
    };
    let mut held = Snapshot::default();
    held.apply(&Revision {
        header,
        nodes: vec![
            Node {
                node: 1,
                generation: 1,
                children_offset: 1,
                children_count: 1,
                ..Node::default()
            },
            Node {
                node: 2,
                generation: 1,
                ..Node::default()
            },
        ],
        children: vec![1, 2],
        ..Revision::default()
    })
    .unwrap();
    let change = Revision {
        header: Header {
            revision: 2,
            base: 1,
            whole: 0,
            roots: 0,
            ..header
        },
        removals: vec![Removal {
            key: 1 | 1 << 32,
            table: Table::Node as u32,
        }],
        ..Revision::default()
    };
    let refusal = held.apply(&change).unwrap_err();
    assert!(
        refusal.contains("node 2") && refusal.contains("no parent"),
        "{refusal}"
    );
    assert!(held.item(1).is_some() && held.item(2).is_some());
}

#[test]
fn refused_change_recovers_whole_and_a_dropped_refusal_stalls() {
    for drop_refusal in [false, true] {
        let mut session = hello(81);
        let first = presented(&mut session);
        let mut held = exact_scene::Snapshot::default();
        held.apply(&first).unwrap();
        session.resize(190., 500., 17.).unwrap();
        let next = session.take().unwrap();
        let mut bad = next.clone();
        bad.header.base += 1;
        assert!(held.apply(&bad).is_err());
        assert_eq!(held.header.revision, first.header.revision);
        if !drop_refusal {
            let ack = Acknowledgement::new(
                next.header.session,
                next.header.revision,
                next.header.generation,
            );
            assert!(unsafe { exact_session_refuse((&mut session as *mut Session).cast(), &ack) });
        }
        let recovered = session.take();
        assert_eq!(
            recovered.is_some(),
            !drop_refusal,
            "dropping refusal must stall this same take path"
        );
        if let Some(recovered) = recovered {
            assert_ne!(recovered.header.whole, 0);
            held.apply(&recovered).unwrap();
            assert_eq!(
                frames(&recovered),
                frames(&hello_at(82, 190., 500., 17.).take().unwrap())
            );
        }
    }
}

#[test]
fn node_zero_parent_is_distinct_from_no_parent() {
    let mut p = exact_scene::Producer::new(1, 1).unwrap();
    let r = p
        .next(exact_scene::Tables {
            roots: vec![0],
            items: vec![
                exact_scene::Item {
                    node: exact_scene::Node {
                        node: 0,
                        generation: 1,
                        ..Default::default()
                    },
                    children: vec![1],
                },
                exact_scene::Item {
                    node: exact_scene::Node {
                        node: 1,
                        generation: 1,
                        ..Default::default()
                    },
                    children: vec![],
                },
            ],
            ..Default::default()
        })
        .unwrap()
        .unwrap();
    unsafe {
        let h = exact_snapshot_create();
        assert!(exact_snapshot_apply(h, (&r as *const Revision).cast()));
        assert_eq!(exact_snapshot_parent(h, 1), 0);
        assert_eq!(exact_snapshot_parent(h, 0), -1);
        exact_snapshot_free(h);
    }
}
#[test]
fn refused_drive_open_reports_once_then_quiet_take_has_no_apply_error() {
    let mut s = hello(90);
    presented(&mut s);
    let step = br#"{"open":"/missing"}"#;
    unsafe {
        let mut len = 0;
        let bytes = exact_session_drive(
            (&mut s as *mut Session).cast(),
            step.as_ptr(),
            step.len(),
            &mut len,
        );
        let result: serde_json::Value =
            serde_json::from_slice(slice::from_raw_parts(bytes, len)).unwrap();
        assert!(result["refusal"]
            .as_str()
            .unwrap_or_default()
            .contains("unknown location"));
    }
    assert!(s.take().is_none());
    assert!(
        s.error.is_empty(),
        "reported open refusal became an apply error: {}",
        s.error
    );
}

#[test]
fn a_reported_location_refusal_does_not_become_a_later_apply_error() {
    let mut s = hello(91);
    presented(&mut s);
    assert!(!s.open("/missing"));
    unsafe {
        let raw = (&mut s as *mut Session).cast();
        let mut len = 0;
        let error = exact_session_error(raw, &mut len);
        assert!(std::str::from_utf8(slice::from_raw_parts(error, len))
            .unwrap()
            .contains("unknown location"));
        assert!(s.take().is_none());
        exact_session_error(raw, &mut len);
        assert_eq!(len, 0, "reported refusal survived into the quiet take");
    }
}

#[test]
fn no_parent_is_outside_the_entire_wire_node_space() {
    let mut p = exact_scene::Producer::new(1, 1).unwrap();
    let r = p
        .next(exact_scene::Tables {
            roots: vec![u32::MAX],
            items: vec![
                exact_scene::Item {
                    node: exact_scene::Node {
                        node: u32::MAX,
                        generation: 1,
                        ..Default::default()
                    },
                    children: vec![0],
                },
                exact_scene::Item {
                    node: exact_scene::Node {
                        node: 0,
                        generation: 1,
                        ..Default::default()
                    },
                    children: vec![],
                },
            ],
            ..Default::default()
        })
        .unwrap()
        .unwrap();
    unsafe {
        let raw = exact_snapshot_create();
        assert!(exact_snapshot_apply(raw, (&r as *const Revision).cast()));
        assert_eq!(exact_snapshot_parent(raw, 0), i64::from(u32::MAX));
        assert_eq!(exact_snapshot_parent(raw, u32::MAX), -1);
        exact_snapshot_free(raw);
    }
}

#[test]
fn withheld_acknowledgement_keeps_the_shown_revision_during_two_updates() {
    fn accepts(early: bool, updates: usize) -> bool {
        let plan=contract::compile("component Counter\n  state count = 0\n  action increment\n    count = count + 1\n  view\n    button press=increment\n      text `${count}`\n").unwrap();
        let mut s = Session::boot::<true>(
            &plan.encode(),
            91,
            390.,
            700.,
            17.,
            Box::new(Measured),
            exact_engine_interim::Links::ALL,
        )
        .unwrap();
        let shown = s.take().unwrap();
        let mut held = exact_scene::Snapshot::default();
        held.apply(&shown).unwrap();
        let node = shown
            .nodes
            .iter()
            .find(|n| n.flags & exact_scene::flag::PRESSABLE != 0)
            .unwrap();
        let ack = Acknowledgement::new(91, shown.header.revision, 1);
        if early {
            s.engine().unwrap().acknowledge(ack);
        }
        for _ in 0..updates {
            assert!(s.post(Event::Shown {
                revision: shown.header.revision,
                generation: node.generation,
                input: Box::new(Event::Press { node: node.node })
            }));
            assert_eq!(s.engine().unwrap().run(), Verdict::Accepted);
            if s.take().is_some() {
                return false;
            }
        }
        assert_eq!(held.header.revision, shown.header.revision);
        assert_eq!(s.engine().unwrap().acknowledge(ack), Verdict::Accepted);
        let next = s.take().unwrap();
        held.apply(&next).unwrap();
        held.tables()
            .sides
            .texts
            .values()
            .any(|(_, text)| text == &updates.to_string())
    }
    for updates in [1, 2] {
        assert!(accepts(false, updates));
        assert!(
            !accepts(true, updates),
            "early acknowledgement seed escaped"
        );
    }
}

include!("../link_table.rs");
/// The selection a generated registry makes for `plan`: create, then one `exact_links_*`
/// export for each link the plan requires.
fn selected(plan: &[u8]) -> Linked {
    let required = exact_engine_interim::Interim::required_links(plan).unwrap();
    let raw = unsafe { crate::links::exact_links_create() };
    macro_rules! select {
        ($($name:ident => $field:ident [$($selection:tt)*]),*) => { $(
            if apple_links!(@required required, $field [$($selection)*]) {
                unsafe { crate::links::$name::select(raw) };
            }
        )* };
    }
    apple_links!(select);
    unsafe { crate::links::Registry::<exact_engine_interim::Declared>::take(raw).linked }
}

#[test]
fn list_seek_registry_selects_the_superset_only_for_a_row_seek() {
    for (command, seek) in [("", false), ("    scrollIntoView(\"feed\", 80)\n", true)] {
        let source = format!(
            r#"component App
  state count = 0
  action go
    count = count + 1
{command}  view
    column
      button "Go" press=go
      list id="feed" virtualized=true height=80 estimated-item-height=20
        for i in range(81) key=i
          text `${{i}}`
"#
        );
        let plan = contract::compile(&source).unwrap().encode();
        assert_eq!(selected(&plan).0.lists.unwrap().has_seek(), seek);
    }
}

fn pressed(session: &mut Session, test_id: &str) -> Verdict {
    let engine = session.engine().unwrap();
    let node = match engine.sync(Question::Find {
        test_id: test_id.into(),
    }) {
        Ok(Answered::Node(Some(node))) => node,
        other => panic!("no node `{test_id}`: {other:?}"),
    };
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    engine.run()
}

/// The walk's shortest panicking sequence on the routed fixture, on the engine a device host
/// builds: `open /items/1; press refused` pushes `/items/b?unread=1`, whose query parameter no
/// route declares. The turn is refused by name, and the next input runs.
#[test]
fn a_pushed_url_the_location_table_refuses_is_a_refused_turn_on_a_device_host() {
    let source = include_str!("../../apps/web-fixture/routes/app.contract");
    let plan = contract::compile(source).unwrap().encode();
    assert!(!exact_engine_interim::Interim::required_inputs(&plan).unwrap());
    let mut s = Session::boot_inputs::<true, false>(
        &plan,
        4,
        390.,
        700.,
        17.,
        Box::new(Measured),
        selected(&plan),
    )
    .unwrap();
    assert!(s.open("exact3:///items/1"), "{}", s.error);
    let url = s.engine().unwrap().url();
    assert_eq!(pressed(&mut s, "refused"), Verdict::CommitRefused);
    let engine = s.engine().unwrap();
    let turn = engine.turns(0).last().unwrap().clone();
    assert_eq!(
        (turn.verdict, turn.writes.len(), &turn.url),
        (Verdict::CommitRefused, 0, &url)
    );
    assert_eq!(engine.url(), url);
    assert_eq!(pressed(&mut s, "next"), Verdict::Accepted);
    assert_eq!(s.engine().unwrap().url(), "/items/b?q=second");
}

/// UIKit refuses, by name, a scene kind or authored role it does not present, and changes
/// nothing; one it presents applies. Seeded (LLP 1177.010 W1): a canvas and a feed.
#[test]
fn a_kind_or_role_uikit_does_not_present_is_refused_by_name() {
    use exact_scene::{Authored, Item, Kind, Node, Role, Tables};
    let revision = |kind: Kind, role: Option<Role>| {
        let mut t = Tables {
            roots: vec![1],
            ..Default::default()
        };
        let node = Node {
            node: 1,
            generation: 1,
            kind: kind as u32,
            ..Default::default()
        };
        t.items.push(Item {
            node,
            children: vec![],
        });
        if let Some(role) = role {
            t.sides
                .roles
                .insert(1, (Authored::new(1, role as u32, 0, 0), String::new()));
        }
        exact_scene::Producer::new(1, 1)
            .unwrap()
            .walked(t)
            .unwrap()
            .unwrap()
    };
    let applied = |r: &Revision| unsafe {
        let raw = exact_snapshot_create();
        let ok = exact_snapshot_apply(raw, (r as *const Revision).cast());
        let mut len = 0;
        let at = exact_snapshot_error(raw, &mut len);
        let error = String::from_utf8_lossy(std::slice::from_raw_parts(at, len)).into_owned();
        let held = (*raw.cast::<Held>()).scene.item(1).is_some();
        exact_snapshot_free(raw);
        (ok, error, held)
    };
    let (ok, error, held) = applied(&revision(Kind::Canvas, None));
    assert!(!ok && !held, "a canvas is refused and nothing is applied");
    assert!(
        error.contains("does not present Canvas (node 1)"),
        "{error}"
    );
    let (ok, error, _) = applied(&revision(Kind::Box, Some(Role::Feed)));
    assert!(
        !ok && error.contains("does not present feed (node 1)"),
        "{error}"
    );
    assert!(applied(&revision(Kind::Box, Some(Role::Heading))).0);
}

const TURN_RETENTION_COUNTER: &str = "component Counter
  state count = 0
  action increment
    count = count + 1
  view
    button press=increment
      text \"Press\"
";

fn check_turn_retention(steps: u64, expected: u64, prepare: impl FnOnce(&mut Session)) {
    let plan = contract::compile(TURN_RETENTION_COUNTER).unwrap().encode();
    let mut session =
        Session::boot::<true>(&plan, 10, 390., 700., 17., Box::new(Measured), registry()).unwrap();
    let revision = presented(&mut session);
    let node = revision
        .nodes
        .iter()
        .find(|node| node.flags & exact_scene::flag::PRESSABLE != 0)
        .unwrap();
    let target = Target::new(revision.header.revision, node.node, node.generation);
    let engine = &mut session.engine().unwrap().engine;
    let first = engine.turns(0)[0].index;
    let start = engine.next_turn_index();
    assert_eq!(start, first + 1);
    prepare(&mut session);
    let raw = (&mut session as *mut Session).cast();
    let clock = std::time::Instant::now();
    for _ in 0..steps {
        assert!(unsafe { exact_session_press(raw, &target) });
        assert!(unsafe { exact_session_run(raw) });
    }
    let engine = &mut session.engine().unwrap().engine;
    let retained = engine.turns(0);
    eprintln!(
        "fixed {steps} presses: {} records in {:?}",
        retained.len(),
        clock.elapsed()
    );
    assert_eq!(engine.next_turn_index(), start + steps);
    assert_eq!(retained.len() as u64, expected, "turn record retention");
    assert_eq!(retained[0].index, start + steps - expected);
}

fn keep_turn_records(session: &mut Session) {
    unsafe { exact_session_keep_turns((session as *mut Session).cast()) };
}

#[test]
fn fixed_session_forgets_finished_turns() {
    for steps in [1_000, 100] {
        check_turn_retention(steps, 1, |_| {});
    }
}

#[test]
fn fixed_session_keeps_turns_when_requested() {
    for steps in [100, 1_000] {
        check_turn_retention(steps, steps + 1, keep_turn_records);
    }
}

#[test]
#[should_panic(expected = "turn record retention")]
fn keeping_without_a_reader_exceeds_the_fixed_session_bound() {
    check_turn_retention(100, 1, keep_turn_records);
}

#[test]
#[should_panic(expected = "turn record retention")]
fn forgetting_with_a_reader_loses_fixed_session_history() {
    check_turn_retention(100, 101, |_| {});
}

// A release product installs its bundled fixtures, so neither reader may keep records.
#[test]
fn fixed_session_forgets_through_inspection_and_fixtures() {
    for steps in [12, 100] {
        check_turn_retention(steps, 1, |session| {
            let step = br#"{"inspect":true}"#;
            let mut len = 0;
            let record: serde_json::Value = unsafe {
                let bytes = exact_session_drive(
                    (session as *mut Session).cast(),
                    step.as_ptr(),
                    step.len(),
                    &mut len,
                );
                serde_json::from_slice(slice::from_raw_parts(bytes, len)).unwrap()
            };
            assert_eq!(record["turns"][0]["index"], 0);
        });
        check_turn_retention(steps, 1, |session| {
            let fixtures = b"[]";
            assert!(unsafe {
                exact_session_fixtures(
                    (session as *mut Session).cast(),
                    fixtures.as_ptr(),
                    fixtures.len(),
                )
            });
        });
    }
}

#[test]
fn snapshot_tracks_modals_scroll_extent_and_lazy_order() {
    let source = "component App
  state open = false
  action toggle
    open = not open
  view
    column
      button press=toggle
        text \"Toggle\"
      scroll height=100 width=200
        column height=350 width=200
          text \"Tall\"
      if open
        view role=\"alertdialog\" aria-label=\"Confirm\"
          text \"Sure?\"
";
    let plan = contract::compile(source).unwrap();
    let mut session = Session::boot::<true>(
        &plan.encode(),
        901,
        390.,
        700.,
        17.,
        Box::new(Measured),
        Links::ALL,
    )
    .unwrap();
    let snap = unsafe { exact_snapshot_create() };
    let rev1 = presented(&mut session);
    assert!(unsafe { exact_snapshot_apply(snap, (&rev1 as *const Revision).cast()) });
    assert!(!unsafe { exact_snapshot_has_modal(snap) });

    // Scroll extent returns the nested child height in one FFI call.
    let scroll_id = rev1
        .nodes
        .iter()
        .find(|n| n.flags & exact_scene::flag::SCROLLS != 0)
        .expect("scroll node")
        .node;
    let (mut w, mut h) = (0.0f32, 0.0f32);
    unsafe { exact_snapshot_scroll_extent(snap, scroll_id, &mut w, &mut h) };
    assert!(
        (w - 200.0).abs() < 0.5 && (h - 350.0).abs() < 0.5,
        "got ({w}, {h})"
    );

    // Lazy reading order populates on demand.
    let mut order_len = 0usize;
    let order_ptr = unsafe { exact_snapshot_order(snap, &mut order_len) };
    assert!(!order_ptr.is_null() && order_len >= 3);

    // Toggling the modal sets and clears exact_snapshot_has_modal.
    let (btn_id, btn_gen) = rev1
        .nodes
        .iter()
        .find(|n| n.flags & exact_scene::flag::PRESSABLE != 0)
        .map(|n| (n.node, n.generation))
        .expect("button node");
    assert!(session.post(Event::Shown {
        revision: rev1.header.revision,
        generation: btn_gen,
        input: Box::new(Event::Press { node: btn_id }),
    }));
    assert_eq!(session.engine().unwrap().run(), Verdict::Accepted);
    let rev2 = presented(&mut session);
    assert!(unsafe { exact_snapshot_apply(snap, (&rev2 as *const Revision).cast()) });
    assert!(unsafe { exact_snapshot_has_modal(snap) });

    assert!(session.post(Event::Shown {
        revision: rev2.header.revision,
        generation: btn_gen,
        input: Box::new(Event::Press { node: btn_id }),
    }));
    assert_eq!(session.engine().unwrap().run(), Verdict::Accepted);
    let rev3 = presented(&mut session);
    assert!(unsafe { exact_snapshot_apply(snap, (&rev3 as *const Revision).cast()) });
    assert!(!unsafe { exact_snapshot_has_modal(snap) });

    unsafe { exact_snapshot_free(snap) };
}
