use super::*;

#[test]
fn inherited_font_weight_and_alignment_publish_on_boot() {
    for weight in [400, 500, 700] {
        let source = format!("component App\n  view\n    view text-align=\"center\" font-weight={weight}\n      text \"title\" testId=\"label\"\n");
        let plan = contract::compile(&source).unwrap();
        let (mut core, mut interim) = pair(&plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert!(run.other.is_none(), "{:?}", run.other);
        for tables in [core.scene.tables(), interim.scene.tables()] {
            let style = tables.sides.typography.values().next().unwrap().0;
            assert_eq!((style.alignment, style.weight), (2, weight));
        }
    }
}

#[test]
fn heading_shorthand_and_named_size_match_the_host_font() {
    let plan = contract::compile("component App\n  view\n    h1 \"Title\"\n").unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for tables in [core.scene.tables(), interim.scene.tables()] {
        let heading = tables.sides.headings.values().next().unwrap().0;
        assert_eq!((heading.level, heading.size, heading.weight), (1, 27., 700));
    }
}

#[test]
fn positioned_child_publishes_its_paint_rank() {
    let plan = contract::compile("component App\n  view\n    view\n      view position=\"relative\" testId=\"layer\"\n      text \"next\"\n").unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    for tables in [core.scene.tables(), interim.scene.tables()] {
        assert_eq!(tables.sides.stacking.values().next().unwrap().0.rank, 1);
    }
}

#[test]
fn fractional_text_receipts_position_the_following_row() {
    let plan = contract::compile(
        "component App\n  view\n    column\n      text \"First\"\n      text \"Second\"\n",
    )
    .unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert_eq!(run.other, None);
    // The current engine keeps the measured height; the core lays the line out at the
    // nearest unit of it, and the row after it starts there.
    let unit = |v: f32| (v * 64.).round() / 64.;
    let wanted = [
        (unit(19.2), unit(19.2), 2. * unit(19.2)),
        (19.2, 19.2, 38.4),
    ];
    for (tables, wanted) in [core.scene.tables(), interim.scene.tables()]
        .iter()
        .zip(wanted)
    {
        let first = tables.items[1].node;
        let second = tables.items[2].node;
        assert_eq!(
            (first.height, second.y, tables.items[0].node.height),
            wanted
        );
    }
}

#[test]
fn native_button_supplies_its_box_and_owns_its_caption_geometry() {
    let p = contract::compile(
        "component App\n  view\n    view\n      button testId=\"go\"\n        text \"Go\"\n",
    )
    .unwrap();
    let (mut core, mut interim) = pair(&p, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert_eq!((run.other, run.geometry), (None, None));
    for tables in [core.scene.tables(), interim.scene.tables()] {
        let button = tables.items[1].node;
        let caption = tables.items[2].node;
        assert_eq!(
            (button.width, button.height, caption.width, caption.height),
            (64., 34., 0., 0.)
        );
    }
}

#[test]
fn a_missing_text_run_and_an_authored_empty_run_match_the_host() {
    for declaration in ["text \"\"", "text"] {
        let p = contract::compile(&format!("component App\n  view\n    {declaration}\n")).unwrap();
        let (mut core, mut interim) = pair(&p, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert_eq!((run.other, run.summed), (None, None), "{declaration}");
    }
}

#[test]
fn invalid_host_height_refuses_open_and_the_next_open_starts_clean() {
    struct FirstHeight(std::cell::Cell<bool>);
    impl Platform for FirstHeight {
        fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
            let mut m = Measurer.measure(text, size, width);
            if self.0.replace(false) {
                m.height = f32::NAN;
            }
            m
        }
    }
    let p = contract::compile("component App\n  view\n    text \"same\"\n").unwrap();
    let host = exact_core_engine::HostInputs {
        viewport: VIEWPORT,
        platform: Box::new(SizeOnly(FirstHeight(true.into()))),
        column: exact_kernel::style::metrics::Column::Web,
    };
    let mut e = CoreEngine::new(&p, 7, host).unwrap();
    assert!(e.open("/").is_err());
    assert!(e.take_revision().unwrap().is_none());
    let (mut clean, _) = hosts(&p, false).unwrap();
    clean.engine.open("/").unwrap();
    e.open("/").unwrap();
    let mut actual = Snapshot::default();
    actual.apply(&e.take_revision().unwrap().unwrap()).unwrap();
    clean.receive().unwrap();
    assert_eq!(actual.header.revision, clean.scene.header.revision);
    assert_eq!(actual.tables(), clean.scene.tables());
}

#[test]
fn relative_font_preserves_the_parent_fraction_in_the_font_row_and_text_receipt() {
    let plan = contract::compile(
        r#"component App
  view
    view font-size=13.125
      view font-size="0.8125em"
        text "styled" font-size="0.75em" testId="label"
"#,
    )
    .unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert_eq!(run.other, None);
    let size = 13.125_f32 * 0.8125 * 0.75;
    let measured = Measurer.measure("styled", size, VIEWPORT.width).height;
    // The core lays the line out at the nearest unit of its measured height.
    let heights = [(measured * 64.).round() / 64., measured];
    for (snapshot, height) in [&core.scene, &interim.scene].into_iter().zip(heights) {
        let tables = snapshot.tables();
        let row = &tables.items[2].node;
        assert_eq!(tables.sides.fonts[&u64::from(row.node)].0.size, size);
        assert_eq!(row.height, height);
    }
}

#[test]
fn relative_insets_move_only_the_authored_child() {
    for direction in ["ltr", "rtl"] {
        for position in ["static", "relative"] {
            for inset in ["left=8", "top=5", "right=3", "bottom=2", "left=8 right=3"] {
                let source = format!("component App\n  view\n    column width=\"100%\" direction=\"{direction}\"\n      view width=40 height=16 position=\"{position}\" {inset}\n      text \"next\"\n");
                match generated::outcome(&source, 0) {
                    generated::Outcome::Ran(run) => assert!(
                        run.class() < 2,
                        "{source}: {:?} {:?}",
                        run.other,
                        run.summed
                    ),
                    _ => panic!("the fixed inset was not compared: {source}"),
                }
            }
        }
    }
}

#[test]
fn overflow_publishes_the_scroll_clip_for_the_computed_axes() {
    for (decl, clipped) in [
        ("overflow=\"auto\"", true),
        ("overflow=\"hidden\"", true),
        ("overflow=\"visible\"", false),
        ("overflow-x=\"visible\" overflow-y=\"auto\"", true),
    ] {
        let source = format!(
            "component App\n  view\n    scroll width=100 height=60 {decl}\n      view height=30\n"
        );
        let plan = contract::compile(&source).unwrap();
        let (mut core, mut interim) = hosts(&plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert_eq!(
            run.class(),
            0,
            "{source} {:?} {:?}",
            run.other,
            run.geometry
        );
        for snap in [core.scene, interim.scene] {
            assert_eq!(
                snap.row::<exact_scene::ClipRect>(snap.tables().roots[0])
                    .is_some(),
                clipped
            );
        }
    }
}

#[test]
fn literal_link_destinations_reach_the_selected_scene() {
    for href in ["/article", "https://example.org/article"] {
        let src = format!("component App\n  view\n    view href=\"{href}\" testId=\"link\"\n      text \"article\"\n");
        let p = contract::compile(&src).unwrap();
        let (mut core, mut interim) = hosts(&p, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert!(run.class() < 2, "{:?} {:?}", run.other, run.summed);
        #[cfg(exact_native)]
        for host in [&core.scene, &interim.scene] {
            let (row, text) = host.tables().sides.hrefs.into_values().next().unwrap();
            assert_eq!(text, href);
            assert_eq!(row.external, u32::from(href.starts_with("https:")));
        }
    }
}

#[test]
fn field_placeholder_tracks_its_committed_binding() {
    let source = "component App\n  state hint = \"First\"\n  action go(v: string)\n    hint = v\n  view\n    input value=\"\" placeholder=hint aria-label=\"Name\" input=go testId=\"label\"\n";
    match generated::outcome(source, 2) {
        generated::Outcome::Ran(run) => {
            assert!(run.class() < 2, "{:?} {:?}", run.other, run.summed)
        }
        generated::Outcome::Refused(keys) => panic!("placeholder refused: {keys}"),
        generated::Outcome::Uncompiled => panic!(
            "placeholder did not compile: {:?}",
            contract::compile(source).err()
        ),
    }
}

#[cfg(exact_native)]
#[test]
fn captured_field_return_requires_the_published_mount_and_commits_its_handler_once() {
    use exact_engine_interim::CapturedInputs;
    let src = r#"component App
  state count = 0
  action send
    count = count + 1
  view
    column
      input submit=send aria-label="Name" testId="owner"
      text count.toString()
"#;
    let p = contract::compile(src).unwrap();
    let mut core = Host::new(CoreEngine::new(&p, 7, measured()).unwrap(), &p);
    let mut reference = Interim::<CapturedInputs<false, true>>::from_captured_plan::<false>(
        &p.encode(),
        7,
        Box::new(Measurer),
        VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    reference.install_field_policy();
    reference.install_field_submit();
    let mut reference = Host::new(reference, &p);
    let mut run = Run::default();
    open(&mut run, &mut core, &mut reference);
    assert!(run.class() < 2, "{:?} {:?}", run.other, run.summed);
    fn drive<E: Engine + ShownInputs + Deadlines>(h: &mut Host<E>) -> Vec<(Verdict, Verdict)> {
        let id = h.engine.shown_identity();
        let Ok(Answered::Node(Some(node))) = h.engine.sync(Question::Find {
            test_id: "owner".into(),
        }) else {
            panic!("missing field")
        };
        let rev = h.scene.header.revision;
        let target =
            exact_scene::Target::new(rev, node, h.scene.item(node).unwrap().node.generation);
        assert!(h.scene.field_accepts_submit(node));
        let event = Event::Submit { target };
        assert_eq!(h.engine.post(event.clone()), Verdict::WrongSession);
        let before = h.engine.turns(0).len();
        let invalid = ShownIdentity {
            construction: Construction {
                session: 17,
                ..id.construction
            },
        };
        assert_eq!(
            h.engine
                .post_shown(invalid, rev, target.generation, event.clone()),
            Verdict::WrongSession
        );
        let mut runs = Vec::new();
        for generation in [target.generation + 1, target.generation] {
            let a = h.engine.post_shown(id, rev, generation, event.clone());
            runs.push((a, h.engine.run()));
        }
        assert_eq!(h.engine.turns(0).len(), before + 1);
        let turns = h.engine.turns(before as u64);
        assert_eq!(turns[0].writes.len(), 1);
        assert_eq!(turns[0].writes[0].value, "1");
        assert_eq!(turns[0].cause, Cause::Event(event));
        let unpublished = h.engine.take_revision().unwrap().unwrap().header;
        assert_eq!(
            h.engine.refuse(Acknowledgement::new(
                unpublished.session,
                unpublished.revision,
                unpublished.generation
            )),
            Verdict::Accepted
        );
        h.receive().unwrap().unwrap();
        let lost = exact_scene::Target::new(unpublished.revision, node, target.generation);
        assert_eq!(
            h.engine.post_shown(
                id,
                lost.revision,
                lost.generation,
                Event::Submit { target: lost }
            ),
            Verdict::Queued
        );
        assert_eq!(h.engine.run(), Verdict::Dropped);
        assert_eq!(h.engine.turns(0).len(), before + 1);

        let mut record = Observation::new(
            h.scene.header.session,
            h.scene.header.revision,
            h.scene.header.generation,
            node,
            target.generation,
            0,
            Observed::Composition as u32,
            Phase::Began as u32,
        );
        record.value_count = 6;
        assert_eq!(
            h.engine.post_shown(
                id,
                record.revision,
                target.generation,
                ShownInput::observation(record, b"secret".to_vec(), true)
            ),
            Verdict::Queued
        );
        let _ = h.engine.run();
        let last = h.engine.turns(0).pop().unwrap();
        assert!(
            matches!(last.cause, Cause::Event(Event::Observed { record, value }) if value.is_empty() && record.value_count == 0 && record.value_offset == 0)
        );
        runs
    }
    let a = drive(&mut core);
    assert_eq!(
        a,
        [
            (Verdict::Queued, Verdict::Dropped),
            (Verdict::Queued, Verdict::Accepted)
        ]
    );
    assert_eq!(a, drive(&mut reference));
    run.checkpoint("submit", &mut core, &mut reference);
    assert!(run.class() < 2, "{:?} {:?}", run.other, run.summed);
}

/// A Return naming a refused revision, posted after later acknowledgements and after
/// the field it was refused under is remounted. The scene accepts any target at or
/// below its held revision whose node generation is live, so neither the last
/// acknowledgement nor the retired mount ends the entry: both engines drop it, and a
/// Return naming the current revision on the new mount commits.
#[cfg(exact_native)]
#[test]
fn a_refused_revision_is_dropped_after_later_acknowledgements_and_a_remount() {
    use exact_engine_interim::CapturedInputs;
    let src = r#"component App
  state count = 0
  state shown = true
  action send
    count = count + 1
  action toggle
    shown = !shown
  view
    column
      if shown
        input submit=send aria-label="Name" testId="owner"
      button "Toggle" press=toggle testId="toggle"
      text count.toString()
"#;
    let p = contract::compile(src).unwrap();
    let mut core = Host::new(CoreEngine::new(&p, 7, measured()).unwrap(), &p);
    let mut reference = Interim::<CapturedInputs<false, true>>::from_captured_plan::<false>(
        &p.encode(),
        7,
        Box::new(Measurer),
        VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    reference.install_field_policy();
    reference.install_field_submit();
    let mut reference = Host::new(reference, &p);
    let mut run = Run::default();
    open(&mut run, &mut core, &mut reference);
    assert!(!run.refused && run.class() < 2, "{:?}", run.other);
    fn field<E: Engine + Deadlines>(h: &mut Host<E>) -> exact_scene::Target {
        let Ok(Answered::Node(Some(node))) = h.engine.sync(Question::Find {
            test_id: "owner".into(),
        }) else {
            panic!("missing field")
        };
        let generation = h.scene.item(node).unwrap().node.generation;
        exact_scene::Target::new(h.scene.header.revision, node, generation)
    }
    fn submit<E: Engine + ShownInputs + Deadlines>(
        h: &mut Host<E>,
        id: ShownIdentity,
        target: exact_scene::Target,
    ) -> (Verdict, Verdict) {
        let event = Event::Submit { target };
        let posted = h
            .engine
            .post_shown(id, target.revision, target.generation, event);
        (posted, h.engine.run())
    }
    fn drive<E: Engine + ShownInputs + Deadlines>(h: &mut Host<E>) -> Vec<(Verdict, Verdict)> {
        let id = h.engine.shown_identity();
        let first = field(h);
        let mut runs = vec![submit(h, id, first)];
        let unpublished = h.engine.take_revision().unwrap().unwrap().header;
        let refusal = Acknowledgement::new(
            unpublished.session,
            unpublished.revision,
            unpublished.generation,
        );
        assert_eq!(h.engine.refuse(refusal), Verdict::Accepted);
        h.receive().unwrap();
        press(h, "toggle");
        press(h, "toggle");
        while h.receive().unwrap().is_some() {}
        let remounted = field(h);
        assert_ne!(
            (remounted.node, remounted.generation),
            (first.node, first.generation),
            "the field is mounted again"
        );
        let lost =
            exact_scene::Target::new(unpublished.revision, remounted.node, remounted.generation);
        runs.push(submit(h, id, lost));
        runs.push(submit(h, id, remounted));
        runs
    }
    let a = drive(&mut core);
    assert_eq!(
        a,
        [
            (Verdict::Queued, Verdict::Accepted),
            (Verdict::Queued, Verdict::Dropped),
            (Verdict::Queued, Verdict::Accepted)
        ]
    );
    assert_eq!(a, drive(&mut reference));
    // Each engine publishes the remounted field as a new handle, which is all the
    // assertion above holds, and the scenes agree after it.
    run.checkpoint("remount", &mut core, &mut reference);
    assert!(run.class() < 2, "{:?} {:?}", run.other, run.summed);
}

#[cfg(exact_native)]
#[test]
fn composition_holds_the_published_value_until_the_matching_completion() {
    let source = r#"component App
  state label = "before"
  action replace
    label = "outside"
  action edit(v: string)
    label = v
  view
    column
      input value=label input=edit submit=replace aria-label="Name" testId="field"
      button "Change" press=replace testId="go"
"#;
    let plan = contract::compile(source).unwrap();
    let mut a = Host::new(CoreEngine::new(&plan, 7, measured()).unwrap(), &plan);
    let mut reference =
        Interim::<exact_engine_interim::CapturedInputs<false, true>>::from_captured_plan::<false>(
            &plan.encode(),
            7,
            Box::new(Measurer),
            VIEWPORT,
            Links::ALL,
        )
        .unwrap();
    reference.install_field_policy();
    reference.install_field_submit();
    let mut b = Host::new(reference, &plan);
    let mut run = Run::default();
    open(&mut run, &mut a, &mut b);
    fn edit<E: Engine + Deadlines + ShownInputs>(h: &mut Host<E>) -> Vec<Option<Verdict>> {
        let identity = h.engine.shown_identity();
        let Ok(Answered::Node(Some(node))) = h.engine.sync(Question::Find {
            test_id: "field".into(),
        }) else {
            panic!("missing field")
        };
        let send = |h: &mut Host<E>, interaction, phase, text: &str| {
            let head = h.scene.header;
            let generation = h.scene.item(node).unwrap().node.generation;
            let mut record = Observation::new(
                head.session,
                head.revision,
                head.generation,
                node,
                generation,
                interaction,
                Observed::Composition as u32,
                phase as u32,
            );
            record.value_count = text.len() as u32;
            assert_eq!(
                h.engine.post_shown(
                    identity,
                    head.revision,
                    generation,
                    ShownInput::observation(record, text.as_bytes().to_vec(), false)
                ),
                Verdict::Queued
            );
            h.engine.run()
        };
        assert_eq!(send(h, 1, Phase::Began, "preedit"), Verdict::Accepted);
        let Ok(Answered::Node(Some(other))) = h.engine.sync(Question::Find {
            test_id: "go".into(),
        }) else {
            panic!("missing button")
        };
        let head = h.scene.header;
        let generation = h.scene.item(other).unwrap().node.generation;
        assert_eq!(
            h.engine.post_shown(
                identity,
                head.revision,
                generation,
                Event::Press { node: other }
            ),
            Verdict::Queued
        );
        assert_eq!(h.engine.run(), Verdict::Accepted);
        let held = h.receive().unwrap();
        assert_eq!(h.scene.row::<exact_scene::Text>(node).unwrap().1, "before");
        assert_eq!(
            send(h, 2, Phase::Completed, "wrong interaction"),
            Verdict::Dropped
        );
        assert_eq!(send(h, 1, Phase::Cancelled, ""), Verdict::Accepted);
        let cancelled = h.receive().unwrap();
        assert_eq!(h.scene.row::<exact_scene::Text>(node).unwrap().1, "outside");
        assert_eq!(send(h, 3, Phase::Changed, "preedit"), Verdict::Accepted);
        assert_eq!(send(h, 3, Phase::Completed, "accepted"), Verdict::Accepted);
        let done = h.receive().unwrap();
        assert_eq!(
            h.scene.row::<exact_scene::Text>(node).unwrap().1,
            "accepted"
        );
        vec![held, cancelled, done]
    }
    assert_eq!(edit(&mut a), edit(&mut b));
    run.checkpoint("composition", &mut a, &mut b);
    assert!(run.class() < 2, "{:?} {:?}", run.other, run.summed);
}

#[cfg(exact_native)]
#[test]
fn fixed_and_light_dark_placeholder_colours_reach_the_field() {
    for (text, values) in [
        ("#123456", [0x123456ff; 2]),
        ("light-dark(#f00, #00f)", [0xff0000ff, 0x0000ffff]),
    ] {
        let src=format!("component App\n  view\n    input placeholder=\"name\" aria-label=\"Name\"\n      ::placeholder\n        color=\"{text}\"\n");
        let p = contract::compile(&src).unwrap();
        let (mut core, mut interim) = hosts(&p, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert!(run.class() < 2, "{:?} {:?}", run.other, run.summed);
        for h in [&core.scene, &interim.scene] {
            let (f, name) = h.tables().sides.fields.into_values().next().unwrap();
            assert_eq!(
                (f.coloured, [f.light, f.dark], name.as_str()),
                (1, values, "name")
            );
        }
    }
}
#[test]
fn shadow_admission_requires_a_carrier_for_each_painted_layer() {
    for (shadow, empty) in [("none", true), ("2px 3px 4px red", false)] {
        let src = format!(
            "component App\n  view\n    button \"Change\" width=120 box-shadow=\"{shadow}\"\n"
        );
        let p = contract::compile(&src).unwrap();
        let set = exact_kernel::style::BoxShadows::parse(shadow).unwrap();
        assert_eq!(set.shadows().is_empty(), empty);
        let gaps = exact_core_link::admit(&p).unwrap().missing;
        assert!(gaps.is_empty(), "{gaps:?}");
        let session =
            exact_core_link::boot(&p, 7, Default::default(), exact_core_plan::StyleColumn::Web)
                .unwrap();
        let row = session.reader().node_at(0).unwrap();
        let paint = session.style_reader().paint(0, &row, [120., 40.]);
        assert_eq!(
            paint.as_ref().map_or(0, |p| p.shadows.len()),
            set.shadows().len()
        );
        let (mut a, mut b) = hosts(&p, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut a, &mut b);
        assert!(run.class() < 2, "{:?} {:?}", run.other, run.summed);
    }
}

#[cfg(all(exact_native, exact_canvas_field_events))]
#[test]
fn captured_focus_and_blur_reach_the_field_and_publish_their_writes() {
    use exact_engine_interim::CapturedInputs;
    let src = r#"component App
  state focused = false
  action focus
    focused = true
  action blur
    focused = false
  view
    column
      input focus=focus blur=blur aria-label="Owner" testId="owner"
      text (focused ? "inside" : "outside")
"#;
    let p = contract::compile(src).unwrap();
    let mut a = Host::new(CoreEngine::new(&p, 7, measured()).unwrap(), &p);
    let mut b = Interim::<CapturedInputs<false, true>>::from_captured_plan::<false>(
        &p.encode(),
        7,
        Box::new(Measurer),
        VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    b.install_field_policy();
    let mut b = Host::new(b, &p);
    let mut run = Run::default();
    open(&mut run, &mut a, &mut b);
    fn send<E: Engine + Deadlines + ShownInputs>(h: &mut Host<E>, kind: exact_scene::NativeEvent) {
        let id = h.engine.shown_identity();
        let Ok(Answered::Node(Some(n))) = h.engine.sync(Question::Find {
            test_id: "owner".into(),
        }) else {
            panic!("missing field")
        };
        let target = exact_scene::Target::new(
            h.scene.header.revision,
            n,
            h.scene.item(n).unwrap().node.generation,
        );
        let event = Event::Native {
            target,
            kind,
            request: 0,
            value: String::new(),
        };
        assert_eq!(
            h.engine
                .post_shown(id, target.revision, target.generation, event),
            Verdict::Queued
        );
        assert_eq!(h.engine.run(), Verdict::Accepted);
    }
    for (kind, want) in [
        (exact_scene::NativeEvent::Focus, "inside"),
        (exact_scene::NativeEvent::Blur, "outside"),
    ] {
        send(&mut a, kind);
        send(&mut b, kind);
        run.checkpoint(want, &mut a, &mut b);
        assert!(run.class() < 2, "{:?} {:?}", run.other, run.summed);
        assert!(a
            .scene
            .tables()
            .sides
            .texts
            .values()
            .any(|(_, s)| s == want));
    }
}

#[test]
fn a_bound_destination_gains_changes_and_clears_its_role_and_hit_target() {
    let source = r#"component App
  state link = ""
  action local
    link = "/news"
  action external
    link = "https://example.org/"
  action clear
    link = ""
  view
    column
      view href=link testId="article"
        text "article"
      button "Local" press=local testId="local"
      button "External" press=external testId="external"
      button "Clear" press=clear testId="clear"
"#;
    let p = contract::compile(source).unwrap();
    let (mut a, mut b) = hosts(&p, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut a, &mut b);
    for (action, _href) in [
        ("local", "/news"),
        ("external", "https://example.org/"),
        ("clear", ""),
    ] {
        press(&mut a, action);
        press(&mut b, action);
        run.checkpoint(action, &mut a, &mut b);
        assert!(run.class() < 2, "{:?} {:?}", run.other, run.summed);
        #[cfg(exact_native)]
        assert_eq!(
            a.scene
                .tables()
                .sides
                .hrefs
                .into_values()
                .map(|(_, s)| s)
                .next()
                .as_deref(),
            (!_href.is_empty()).then_some(_href)
        );
    }
}
pub(super) fn press<E: Engine + Deadlines>(host: &mut Host<E>, name: &str) {
    let Ok(Answered::Node(Some(node))) = host.engine.sync(Question::Find {
        test_id: name.into(),
    }) else {
        panic!("missing {name}")
    };
    assert_eq!(
        host.send(Event::Press { node }),
        (Verdict::Queued, Verdict::Accepted)
    );
}

#[test]
fn inherited_computed_direction_above_a_platform_button_requires_its_control_style() {
    let p = contract::compile(
        r#"component App
  state dir = "ltr"
  action edit
    dir = "rtl"
  view
    column direction=dir
      button "Edit" press=edit
"#,
    )
    .unwrap();
    assert!(exact_core_link::admit(&p)
        .unwrap()
        .missing
        .contains_key("style-binding.control-inheritance"));
}

/// A relatively shifted box inside a scroll container extends the scroll range to
/// where it is drawn, 70, in both engines: the solvers count the shifted box.
#[test]
fn a_shifted_box_in_a_scroll_container_extends_the_range_in_both_engines() {
    for inset in ["top=100", "top=0"] {
        let source = format!("component App\n  view\n    scroll height=60 testId=\"port\"\n      view position=\"relative\" {inset} height=30\n");
        match generated::scrolled(&source, 0, &["port"]) {
            generated::Outcome::Ran(run) => {
                assert!(run.class() < 2, "{:?} {:?}", run.other, run.summed)
            }
            _ => panic!("the box under {inset} was not compared"),
        }
    }
}

#[test]
fn review_textarea_nowrap_preserves_newlines_in_intrinsic_measurement() {
    let plan = contract::compile(
        r#"component App
  view
    column
      textarea aria-label="Two lines" appearance="none" value="first\nsecond" white-space="nowrap" testId="two"
      input aria-label="One line" appearance="none" value="first" white-space="nowrap" testId="one"
"#,
    )
    .unwrap();
    // The sample has no soft wrapping, so the textarea's implied overflow-wrap is unused.
    let field = properties::subject(&plan, "two");
    let plan = properties::with_binding(
        plan,
        field,
        exact_plan::BindingKind::Style,
        exact_kernel::StyleId::OverflowWrap as u16,
        None,
    );
    struct Whitespace;
    impl StyledPlatform for Whitespace {
        fn measure(&self, request: &exact_scene::text::Measurement<'_>) -> Metrics {
            use exact_kernel::text::{MonospaceMeasurer, TextMeasurer};
            let measured = MonospaceMeasurer::default().measure(request);
            Metrics::new(
                measured.width,
                measured.height,
                measured.first_baseline.unwrap_or_default(),
            )
        }
    }
    let mut core = Host::new(
        CoreEngine::new(
            &plan,
            7,
            exact_core_engine::HostInputs {
                platform: Box::new(Whitespace),
                ..measured()
            },
        )
        .unwrap(),
        &plan,
    );
    let current = Interim::from_styled_plan(
        &plan.encode(),
        7,
        Box::new(Whitespace),
        VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    let mut current = Host::new(current, &plan);
    let mut run = Run::default();
    open(&mut run, &mut core, &mut current);
    fn check<E: Engine + Deadlines>(host: &mut Host<E>) {
        let two = generated::find(host, "two").unwrap();
        let one = generated::find(host, "one").unwrap();
        let height = |n| host.scene.item(n).unwrap().node.height;
        assert!(
            height(two) >= height(one) + 10.,
            "two lines: {}, one line: {}",
            height(two),
            height(one)
        );
    }
    check(&mut core);
    check(&mut current);
    assert!(run.class() < 2, "{:?}", run.other);
}

#[test]
fn review_label_edit_keeps_stacking_until_opacity_changes() {
    for retained in [8, 64] {
        let source = include_str!("../fixtures/opacity-label.contract").to_owned()
            + &"      view opacity=(dim ? 0.75 : 1) width=32 height=1\n".repeat(retained);
        let plan = contract::compile(&source).unwrap();
        let (mut host, _) = hosts(&plan, false).unwrap();
        host.engine.open("/").unwrap();
        assert_eq!(host.receive().unwrap(), Some(Verdict::Accepted));
        let layer = u64::from(generated::find(&mut host, "layer").unwrap());
        let stacking = host.scene.tables().sides.stacking[&layer].0;
        let started = std::time::Instant::now();
        let before = host.engine.table_work().unwrap_or_default();
        let node = generated::find(&mut host, "edit").unwrap();
        assert_eq!(
            host.send(Event::Text {
                node,
                text: "after".into()
            })
            .1,
            Verdict::Accepted
        );
        assert_eq!(host.receive().unwrap(), Some(Verdict::Accepted));
        let tables = host.scene.tables();
        assert_eq!(tables.sides.labels[&layer].1, "after");
        assert_eq!(tables.sides.stacking[&layer].0, stacking);
        let after = host.engine.table_work().unwrap_or_default();
        #[cfg(debug_assertions)]
        {
            let visits = after.sites_projected - before.sites_projected;
            eprintln!(
                "{retained} retained, {visits} projections, {} ns",
                started.elapsed().as_nanos()
            );
            assert_eq!(visits, 1);
        }
        let _ = (started, before, after);
        let node = generated::find(&mut host, "lighten").unwrap();
        assert_eq!(host.send(Event::Press { node }).1, Verdict::Accepted);
        assert_eq!(host.receive().unwrap(), Some(Verdict::Accepted));
        assert_ne!(
            host.scene.tables().sides.stacking.get(&layer).map(|p| p.0),
            Some(stacking)
        );
    }
}

#[cfg(exact_native)]
#[test]
fn review_cart_alert_ok_is_the_cancel_style() {
    let source = r#"component App
  view
    view id="cart-alert" role="alertdialog" aria-label="Could not update cart" testId="alert"
      text "Try again"
      button commandfor="cart-alert" command="close" testId="ok"
        text "OK"
      button commandfor="cart-alert" command="close" destructive=true testId="remove"
        text "Remove"
      button testId="plain"
        text "Keep shopping"
"#;
    let plan = contract::compile(source).unwrap();
    let wrong = contract::compile(&source.replacen(
        "commandfor=\"cart-alert\"",
        "commandfor=\"elsewhere\"",
        1,
    ))
    .unwrap();
    let missing = exact_core_link::admit(&wrong).unwrap().missing;
    assert_eq!(missing.get("prop.commandfor"), Some(&1));
    let (mut core, mut current) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut current);
    fn check<E: Engine + Deadlines>(host: &mut Host<E>) {
        let alert = generated::find(host, "alert").unwrap();
        let close = exact_scene::native_command("close").unwrap();
        for (name, style) in [("ok", 1), ("remove", 2), ("plain", 0)] {
            let node = u64::from(generated::find(host, name).unwrap());
            let tables = host.scene.tables();
            let part = tables.sides.dialogparts[&node].0;
            assert_eq!((part.owner, part.style), (alert, style));
            let invocation = tables
                .sides
                .invocations
                .get(&node)
                .map(|p| (p.0.target, p.0.command));
            assert_eq!(invocation, (name != "plain").then_some((alert, close)));
        }
    }
    check(&mut core);
    check(&mut current);
}

#[cfg(exact_native)]
#[test]
fn review_nested_alert_role_preserves_the_outer_close_invocation() {
    let source = r#"component App
  state nested = false
  action enter
    nested = true
  view
    column
      button press=enter testId="enter"
        text "Enter"
      view role="alertdialog" id="outer" testId="outer"
        view role=(nested ? "alertdialog" : "status") id="inner" testId="inner"
          button command="close" commandfor="outer" testId="close"
            text "Close"
"#;
    let close = exact_scene::native_command("close").unwrap();
    fn read<E: Engine + Deadlines>(host: &mut Host<E>, name: &str) -> (u32, u32, u32) {
        let owner = generated::find(host, name).unwrap();
        let outer = generated::find(host, "outer").unwrap();
        let button = u64::from(generated::find(host, "close").unwrap());
        let tables = host.scene.tables();
        let invocation = tables.sides.invocations[&button].0;
        assert_eq!(invocation.target, outer);
        let part = tables.sides.dialogparts[&button].0;
        assert_eq!(part.owner, owner);
        (invocation.command, part.part, part.style)
    }
    for (id, style) in [("inner", 0), ("outer", 1)] {
        let marker = "id=\"inner\"";
        assert_eq!(source.matches(marker).count(), 1);
        let source = source.replace(marker, &format!("id=\"{id}\""));
        let plan = contract::compile(&source).unwrap();
        let (mut core, mut current) = hosts(&plan, false).unwrap();
        open(&mut Run::default(), &mut core, &mut current);
        assert_eq!(read(&mut core, "outer"), (close, 4, 1));
        assert_eq!(read(&mut current, "outer"), (close, 4, 1));
        let enter = contract_difftest::script::Event::Tap("enter".into());
        for result in [
            case_input(&mut core, &enter),
            case_input(&mut current, &enter),
        ] {
            assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
        }
        assert_eq!(core.receive().unwrap(), Some(Verdict::Accepted));
        assert_eq!(current.receive().unwrap(), Some(Verdict::Accepted));
        assert_eq!(read(&mut current, "inner"), (close, 4, style));
        assert_eq!(read(&mut core, "inner"), (close, 4, style));
        let role = "(nested ? \"alertdialog\" : \"status\")";
        assert_eq!(source.matches(role).count(), 1);
        let nested = contract::compile(&source.replace(role, "\"alertdialog\"")).unwrap();
        let (mut fresh_core, mut fresh_reference) = hosts(&nested, false).unwrap();
        open(&mut Run::default(), &mut fresh_core, &mut fresh_reference);
        assert_eq!(read(&mut fresh_core, "inner"), (close, 4, style));
        assert_eq!(read(&mut fresh_reference, "inner"), (close, 4, style));
    }
}

#[cfg(exact_native)]
#[test]
fn review_native_opacity_keeps_both_signed_zero_alternatives() {
    let source = r#"component App
  state outer = false
  state inner = false
  action setInner
    inner = true
  action setOuter
    outer = true
  view
    column
      view opacity=(outer ? 0.0 : (inner ? -0.0 : 1.0)) testId="layer"
      button press=setInner testId="inner"
        text "Inner"
      button press=setOuter testId="outer"
        text "Outer"
"#;
    let plan = contract::compile(source).unwrap();
    let (mut core, mut current) = hosts(&plan, false).unwrap();
    fn check(host: &mut Host<impl Engine + Deadlines>) {
        host.engine.open("/").unwrap();
        assert_eq!(host.receive().unwrap(), Some(Verdict::Accepted));
        let layer = u64::from(generated::find(host, "layer").unwrap());
        for name in ["inner", "outer"] {
            let node = generated::find(host, name).unwrap();
            assert_eq!(host.send(Event::Press { node }).1, Verdict::Accepted);
            // Equal visual opacity can leave the host's revision unchanged.
            if let Some(verdict) = host.receive().unwrap() {
                assert_eq!(verdict, Verdict::Accepted);
            }
            assert_eq!(host.scene.tables().sides.effects[&layer].0.opacity, 0.);
        }
    }
    check(&mut current);
    check(&mut core);
}

#[cfg(exact_native)]
#[test]
fn review_close_refuses_an_id_that_resolves_to_an_ordinary_view() {
    let ordinary = "      view id=\"notice\" testId=\"ordinary\"\n";
    let alert = r#"      view id="notice" role="alertdialog" testId="alert"
        button command="close" commandfor="notice" testId="close"
          text "Close"
"#;
    fn check(host: &mut Host<impl Engine + Deadlines>, expected: &str) {
        host.engine.open("/").unwrap();
        assert_eq!(host.receive().unwrap(), Some(Verdict::Accepted));
        let button = u64::from(generated::find(host, "close").unwrap());
        let target = generated::find(host, expected).unwrap();
        let tables = host.scene.tables();
        assert_eq!(tables.sides.invocations[&button].0.target, target);
        assert_eq!(tables.sides.dialogparts[&button].0.style, 1);
    }
    for (first, second, expected) in [(ordinary, alert, "ordinary"), (alert, ordinary, "alert")] {
        let plan = contract::compile(&format!(
            "component App\n  view\n    column\n{first}{second}"
        ))
        .unwrap();
        check(&mut reference_host(&plan).unwrap(), expected);
        let missing = exact_core_link::admit(&plan).unwrap().missing;
        if expected == "ordinary" {
            assert_eq!(missing.get("prop.commandfor"), Some(&1), "{missing:?}");
            assert!(CoreEngine::new(&plan, 7, measured()).is_err());
        } else {
            assert!(missing.is_empty(), "{missing:?}");
            let (mut core, _) = hosts(&plan, false).unwrap();
            check(&mut core, expected);
        }
    }
}

#[cfg(exact_native)]
#[test]
fn review_close_refuses_an_alert_repeated_by_a_keyed_loop() {
    let source = r#"component App
  state rows = ["a", "b"]
  view
    column
      for row in rows key=row
        view id="notice" role="alertdialog" testId="alert"
          button command="close" commandfor="notice" testId="close"
            text "Close"
"#;
    let marker = "      for row in rows key=row\n";
    assert_eq!(source.matches(marker).count(), 1);
    let plan = contract::compile(source).unwrap();
    // The reference host resolves every instance's close to the first mounted alert.
    let mut reference = reference_host(&plan).unwrap();
    reference.engine.open("/").unwrap();
    assert_eq!(reference.receive().unwrap(), Some(Verdict::Accepted));
    let first = generated::find(&mut reference, "alert").unwrap();
    let tables = reference.scene.tables();
    let targets: Vec<_> = tables
        .sides
        .invocations
        .values()
        .map(|p| p.0.target)
        .collect();
    assert_eq!(targets, [first, first]);
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert_eq!(missing.get("prop.commandfor"), Some(&1), "{missing:?}");
    assert!(CoreEngine::new(&plan, 7, measured()).is_err());
    // A conditional arm holds one live instance, so the same alert is admitted there.
    let single = contract::compile(&source.replace(marker, "      if true\n")).unwrap();
    let missing = exact_core_link::admit(&single).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");
    let (mut core, _) = hosts(&single, false).unwrap();
    core.engine.open("/").unwrap();
    assert_eq!(core.receive().unwrap(), Some(Verdict::Accepted));
    let button = u64::from(generated::find(&mut core, "close").unwrap());
    let alert = generated::find(&mut core, "alert").unwrap();
    assert_eq!(
        core.scene.tables().sides.invocations[&button].0.target,
        alert
    );
}

#[cfg(exact_native)]
#[test]
fn review_negative_z_index_alternative_is_a_closed_value() {
    let source = r#"component App
  state behind = false
  action flip
    behind = true
  view
    view position="relative"
      view position="relative" z-index=(behind ? -1 : 1) testId="layer"
      view position="relative" testId="other"
      button press=flip testId="flip"
        text "Flip"
"#;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");
    let (mut core, mut current) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut current);
    let rank = |host: &mut Host<CoreEngine>| {
        let layer = u64::from(generated::find(host, "layer").unwrap());
        let tables = host.scene.tables();
        tables
            .sides
            .stacking
            .get(&layer)
            .map_or(0, |row| row.0.rank)
    };
    let front = rank(&mut core);
    let flip = contract_difftest::script::Event::Tap("flip".into());
    for result in [
        case_input(&mut core, &flip),
        case_input(&mut current, &flip),
    ] {
        assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
    }
    run.checkpoint("behind", &mut core, &mut current);
    assert!(run.other.is_none(), "{:?}", run.other);
    // The negative alternative keeps its sign: the layer moves below its sibling.
    assert!(front > 0);
    assert!(rank(&mut core) < 0, "{front}");
}

/// A box or text style that one branch leaves as `none` removes its declaration, as the
/// current engine does, and journals no invalid value on boot or on either change.
#[test]
fn a_style_branch_of_none_clears_without_a_journal_line() {
    let source = r##"component App
  state active = false
  action go
    active = not active
  view
    column
      button "Go" press=go testId="go"
      view padding-top=(active ? 12 : none) testId="box"
        text "label" color=(active ? "#ff0000" : none) testId="label"
"##;
    let plan = contract::compile(source).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");
    let mut run = Run::default();
    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    open(&mut run, &mut core, &mut interim);
    let quiet = |lines: Vec<String>| lines.iter().all(|line| !line.contains("invalid"));
    assert!(
        quiet(core.engine.journal_lines()),
        "{:?}",
        core.engine.journal_lines()
    );
    let mut tops = vec![];
    for press in 0..2 {
        let step = format!("press {press}");
        let input = contract_difftest::script::Event::Tap("go".into());
        let verdicts = (
            case_input(&mut core, &input),
            case_input(&mut interim, &input),
        );
        run.compare(&step, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(&step, &mut core, &mut interim);
        for lines in [core.engine.journal_lines(), interim.engine.journal_lines()] {
            assert!(quiet(lines.clone()), "{step}: {lines:?}");
        }
        let node = generated::find(&mut core, "box").unwrap();
        tops.push(core.scene.item(node).unwrap().node.height);
    }
    assert!(run.other.is_none(), "{:?}", run.other);
    // The padding is applied, then removed.
    assert!(tops[0] > tops[1], "{tops:?}");
}

/// A direction its author wrote flags right-to-left text; one the compiler implied, its
/// binding's written bit cleared, flags none. Both engines publish the same flags.
#[test]
fn an_implied_direction_flags_no_right_to_left_text() {
    use exact_scene::{flag::LAYOUTRTL, Kind};
    for written in [true, false] {
        let mut plan = contract::compile(
            "component App\n  view\n    view direction=\"rtl\"\n      text \"label\" testId=\"label\"\n",
        )
        .unwrap();
        let mut directions = 0;
        for b in plan.bindings.to_mut() {
            if b.kind == exact_plan::BindingKind::Style
                && b.id == exact_kernel::StyleId::Direction as u16
            {
                b.written = written;
                directions += 1;
            }
        }
        assert_eq!(directions, 1);
        let plan = Plan::decode(&plan.encode()).unwrap();
        let (mut core, mut interim) = pair(&plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        assert!(run.other.is_none(), "written {written}: {:?}", run.other);
        for tables in [core.scene.tables(), interim.scene.tables()] {
            let text = (tables.items.iter())
                .find(|item| item.node.kind == Kind::Text as u32)
                .unwrap();
            assert_eq!(
                text.node.flags & LAYOUTRTL != 0,
                written,
                "written {written}"
            );
        }
    }
}

#[cfg(exact_native)]
#[test]
fn apple_text_and_appearance_scroll_snap_match_interim() {
    use contract_difftest::script::Event;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");

    let text_plan = contract::compile_path(&root.join("apple-text/app.contract")).unwrap();
    let missing = exact_core_link::admit(&text_plan).unwrap().missing;
    assert!(missing.is_empty(), "apple-text: {missing:?}");
    let (mut core, mut interim) = hosts(&text_plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "apple-text: {:?}", run.other);
    assert_eq!(core.scene.tables().sides.snapports.len(), 1);
    assert_eq!(core.scene.tables().sides.snapareas.len(), 2);

    let app_plan = contract::compile_path(&root.join("apple-appearance/app.contract")).unwrap();
    let missing = exact_core_link::admit(&app_plan).unwrap().missing;
    assert!(missing.is_empty(), "apple-appearance: {missing:?}");
    let (mut core, mut interim) = hosts(&app_plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(
        run.other.is_none(),
        "apple-appearance open: {:?}",
        run.other
    );
    assert_eq!(core.scene.tables().sides.snapports.len(), 1);
    assert_eq!(core.scene.tables().sides.snapareas.len(), 3);

    for (label, target, ports, areas) in [
        ("stage-1-proximity", "advance", 1, 3),
        ("stage-2-none", "advance", 0, 0),
        ("toggle-disabled", "toggle-disabled", 0, 0),
    ] {
        let ev = Event::Tap(target.into());
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(label, &mut core, &mut interim);
        assert!(
            run.other.is_none(),
            "apple-appearance {label}: {:?}",
            run.other
        );
        assert_eq!(core.scene.tables().sides.snapports.len(), ports, "{label}");
        assert_eq!(core.scene.tables().sides.snapareas.len(), areas, "{label}");
    }
}

#[cfg(exact_native)]
#[test]
fn web_fixture_products_and_dynamic_href_match_interim() {
    use contract_difftest::script::Event;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let products = contract::compile_path(&root.join("web-fixture/products/app.contract")).unwrap();
    let missing = exact_core_link::admit(&products).unwrap().missing;
    assert!(missing.is_empty(), "web-fixture/products: {missing:?}");
    let (mut core, mut interim) = hosts(&products, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "products open: {:?}", run.other);
    for target in ["filter-storage", "filter-light", "filter-all"] {
        let ev = Event::Tap(target.into());
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(target, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(target, &mut core, &mut interim);
        assert!(run.other.is_none(), "products {target}: {:?}", run.other);
    }

    let toggle = r#"component App
  state step = 0
  action next
    step = step + 1
  view
    column width=200
      button press=next testId="next"
        text "Next"
      button appearance="none" height=60 href=(step == 0 ? "/a" : step == 1 ? "" : step == 2 ? "https://example.com" : "mailto:hi@example.com") testId="dyn"
        text "Go"
"#;
    let plan = contract::compile(toggle).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "dynamic href toggle: {missing:?}");
    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "toggle open: {:?}", run.other);
    for step in 1..=3 {
        let label = format!("step-{step}");
        let ev = Event::Tap("next".into());
        let verdicts = (case_input(&mut core, &ev), case_input(&mut interim, &ev));
        run.compare(&label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(&label, &mut core, &mut interim);
        assert!(run.other.is_none(), "toggle {label}: {:?}", run.other);
    }

    let invalid = r#"component App
  state bad = false
  action break_href
    bad = true
  view
    column
      button press=break_href testId="go"
        text "Break"
      button appearance="none" href=(bad ? "relative-no-slash" : "/ok") testId="dyn"
        text "Go"
"#;
    let plan = contract::compile(invalid).unwrap();
    assert!(exact_core_link::admit(&plan).unwrap().missing.is_empty());
    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "invalid open: {:?}", run.other);
    let ev = Event::Tap("go".into());
    assert_eq!(
        case_input(&mut core, &ev),
        Ok((Verdict::Queued, Verdict::Accepted))
    );
    assert_eq!(
        case_input(&mut interim, &ev),
        Ok((Verdict::Queued, Verdict::Accepted))
    );
    let core_err = core.receive().unwrap_err();
    let interim_err = interim.receive().unwrap_err();
    assert_eq!(core_err, interim_err, "invalid href refusal message");
    assert!(core_err.contains("relative-no-slash"), "{core_err}");
}
