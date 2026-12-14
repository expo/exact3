use super::*;

#[test]
fn local_card_drop_reads_live_membership_and_window_point() {
    let source = r#"
component App:
  state members: string[] = ["old", "a\nb", "É"]
  state received = ""
  action add(c: string, e: DragEvent):
    members = members.concat(e.items.map((it) => it.data))
    received = `${c}/${e.items.map((it) => it.type).join("")}/${e.items.map((it) => it.data).join("")}/${e.clientX}/${e.offsetY}`
  view:
    column:
      view dropAccept="x-exact/landmark" dropReject=members drop=add("places") testId="tile":
        text "Places"
      text `${received}/${members.length}` testId="result"
"#;
    let _plan = contract::compile(source).unwrap();
    for leaf in ["input", "text"] {
        let bad = source
            .replace("view dropAccept", &format!("{leaf} dropAccept"))
            .replace(":\n        text \"Places\"", "");
        let error = contract::compile(&bad).err().unwrap();
        assert_eq!(error.id, "lower-attr-tag", "{error:?}");
        assert!(error.message.contains("dropAccept"), "{error:?}");
    }
    for bad in [
        source.replace("dropReject=members", "dropReject=true"),
        source.replace("dropAccept=\"x-exact/landmark\"", ""),
        source.replace("x-exact/landmark", "text/plain"),
        source.replace("drop=add(\"places\")", ""),
    ] {
        assert!(contract::compile(&bad).is_err(), "{bad}");
    }
    #[cfg(exact_native)]
    {
        let (mut h, _) = host(&_plan);
        let id = h.node("tile");
        let (row, policy) = h.scene.row::<exact_scene::DropTarget>(id).unwrap();
        assert_eq!(&policy[..row.type_end as usize], "x-exact/landmark");
        assert!(policy.ends_with("old\na%0Ab\n%C3%89\n"), "{policy:?}");
        let revision = h.scene.header.revision;
        let generation = h.scene.item(id).unwrap().node.generation;
        let post = |kind: &str, x: &str, data: &str, generation| Event::Shown {
            revision,
            generation,
            input: Box::new(Event::Native {
                target: exact_scene::Target::new(revision, id, generation),
                kind: exact_scene::NativeEvent::LocalDrop,
                request: 0,
                value: format!("{kind}\n{x}\n74\n8\n12.5\n{data}"),
            }),
        };
        let t = "x-exact/landmark";
        assert!(h
            .engine
            .admit_shown_input(post(t, "9", "stale", generation + 1), true)
            .is_err());
        for (kind, x, data) in [
            ("x-exact/place", "9", "wrong"),
            (t, "NaN", "bad"),
            (t, "9", "old"),
            (t, "9", "a\nb"),
            (t, "9", "É"),
            (t, "17.25", "山\n42"),
            (t, "21", "山\n42"),
        ] {
            let event = h
                .engine
                .admit_shown_input(post(kind, x, data, generation), true)
                .unwrap();
            assert_eq!(h.engine.post(event), Verdict::Queued);
            h.engine.run();
        }
        h.apply(&Op::Present);
        let result = h.node("result");
        assert_eq!(
            h.scene.row::<exact_scene::Text>(result).unwrap().1,
            "places/x-exact/landmark/山\n42/17.25/12.5/4"
        );
    }
}

#[test]
fn local_preview_reaims_without_reading_or_inserting_the_item() {
    let source = r#"
component App:
  state trace = ""
  state blocked = false
  action disable:
    blocked = true
  state members: string[] = []
  action hover(name: string):
    trace = trace + name
  action unhover:
    trace = trace + "-"
  action step(s: string, e: DragEvent):
    trace = trace + s + `${e.clientX}/${e.offsetY}/${e.items.length};`
  action commit(e: DragEvent):
    members = members.concat(e.items.map((it) => it.data))
  view:
    column:
      button press=disable testId="disable":
        text "Disable"
      view disabled=blocked dropAccept="x-exact/landmark" dropReject=members drop=commit dragenter=step("E") dragover=step("O") dragleave=step("L") testId="tile":
        view dragenter=hover("+") dragover=step("C") dragleave=unhover testId="card":
          text "Here"
      text `${trace}${members.join(",")}` testId="result"
"#;
    let _plan = contract::compile(source).unwrap();
    #[cfg(exact_native)]
    {
        use exact_scene::NativeEvent::*;
        let (mut h, _) = host(&_plan);
        let tile = h.node("tile");
        let card = h.node("card");
        let event = |h: &Host, id, kind, x| {
            let revision = h.scene.header.revision;
            let generation = h.scene.item(id).unwrap().node.generation;
            Event::Shown {
                revision,
                generation,
                input: Box::new(Event::Native {
                    target: exact_scene::Target::new(revision, id, generation),
                    kind,
                    request: 0,
                    value: format!("x-exact/landmark\n{x}\n90\n1\n4\n42"),
                }),
            }
        };
        for (id, kind, x) in [
            (tile, LocalEnter, 20),
            (tile, LocalOver, 23),
            (card, LocalEnter, 24),
            (card, LocalOver, 24),
            (card, LocalLeave, 25),
            (tile, LocalLeave, 26),
            (tile, LocalEnter, 27),
            (tile, LocalDrop, 29),
            (tile, LocalOver, 30),
            (tile, LocalDropPreviewed, 30),
            (tile, LocalDrop, 31),
        ] {
            let event = event(&h, id, kind, x);
            let input = h.engine.admit_shown_input(event, true).unwrap();
            assert_eq!(h.engine.post(input), Verdict::Queued);
        }
        while h.engine.run() != Verdict::Idle {}
        h.apply(&Op::Present);
        let result = h.node("result");
        assert_eq!(
            h.scene.row::<exact_scene::Text>(result).unwrap().1,
            "E20/4/0;O23/4/0;+C24/4/0;-L26/4/0;E27/4/0;L30/4/0;42"
        );

        let (mut h, _) = host(&_plan);
        let tile = h.node("tile");
        let enter = event(&h, tile, LocalEnter, 40);
        let release = event(&h, tile, LocalDropPreviewed, 41);
        let input = h.engine.admit_shown_input(enter, true).unwrap();
        assert_eq!(h.engine.post(input), Verdict::Queued);
        while h.engine.run() != Verdict::Idle {}
        h.apply(&Op::Press("disable"));
        h.apply(&Op::Present);
        let input = h.engine.admit_shown_input(release, true).unwrap();
        assert!(matches!(
            input,
            Event::Native {
                kind: LocalLeave,
                ..
            }
        ));
        assert_eq!(h.engine.post(input), Verdict::Queued);
        while h.engine.run() != Verdict::Idle {}
        h.apply(&Op::Present);
        let result = h.node("result");
        assert_eq!(
            h.scene.row::<exact_scene::Text>(result).unwrap().1,
            "E40/4/0;L41/4/0;"
        );
    }
}
