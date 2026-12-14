#[test]
fn bar_menu_projects_checked_rows_and_routes_the_selected_press() {
    use crate::failure_tests::{Host, Op};
    let plan=contract::compile(r#"routes nav:
  home "/"
  detail "/detail"
component App:
  state checked = false
  action toggle:
    checked = !checked
  action next:
    nav = push(nav, "/detail")
  view:
    main:
      for e in stack(nav) key=e.id:
        column navigationKey=`${e.id}`:
          header:
            h2 "Page"
            row role="group":
              button popovertarget="choices" testId="open":
                text "Collections"
          column id="choices" popover="auto" role="menu" testId="menu":
            for i in ["Lake", "City"] key=i:
              button role="menuitemcheckbox" aria-checked=checked press=toggle popovertarget="choices" popovertargetaction="hide" testId=i:
                text i
          button press=next testId="next":
            text "Next"
"#).unwrap();
    let mut h = Host::new(&plan);
    let opened = h.apply(&Op::Open("/"));
    let taken = h.apply(&Op::Present);
    assert!(taken.starts_with("taken"), "{opened}, {taken}");
    let button = h.node("open");
    let menu = h.node("menu");
    let lake = h.node("Lake");
    for checked in [false, true] {
        assert!(h.scene.row::<exact_scene::ChromeItem>(button).is_some());
        assert!(h.scene.accepts_target(&exact_scene::Target::new(
            h.scene.header.revision,
            button,
            h.scene.item(button).unwrap().node.generation
        )));
        assert_eq!(
            h.scene
                .row::<exact_scene::Invocation>(button)
                .unwrap()
                .0
                .target,
            menu
        );
        assert_eq!(
            h.scene
                .row::<exact_scene::DialogPart>(lake)
                .unwrap()
                .0
                .owner,
            menu
        );
        assert_eq!(
            h.scene.row::<exact_scene::Authored>(lake).unwrap().0.state
                & exact_scene::state::CHECKED
                != 0,
            checked
        );
        assert!(h.scene.accepts_target(&exact_scene::Target::new(
            h.scene.header.revision,
            lake,
            h.scene.item(lake).unwrap().node.generation
        )));
        h.apply(&Op::Press("Lake"));
        assert!(h.apply(&Op::Present).starts_with("taken"));
    }

    h.apply(&Op::Press("next"));
    assert!(h.apply(&Op::Present).starts_with("taken"));
    let pairs: Vec<_> = h
        .scene
        .all_reading_order()
        .into_iter()
        .filter_map(|id| {
            let bar = h.scene.row::<exact_scene::ChromeItem>(id)?.0;
            let target = h.scene.row::<exact_scene::Invocation>(id)?.0.target;
            assert_eq!(h.scene.parent(target), Some(bar.route));
            Some((bar.route, target))
        })
        .collect();
    assert_eq!(pairs.len(), 2);
    assert_ne!(pairs[0].1, pairs[1].1);
}

#[test]
fn context_menu_aims_before_reading_nested_checks() {
    use crate::failure_tests::{Host, Op};
    use exact_engine_api::*;
    use exact_scene::{Authored, ContextMenu, Invocation, NativeEvent, Target};
    let source = r#"routes nav:
  home "/"
component App:
  state aimed = ""
  state saved = ""
  action aim(item: string):
    aimed = item
  action save:
    saved = aimed
  view:
    main:
      for e in stack(nav) key=e.id:
        column navigationKey=`${e.id}`:
          for item in ["Lake", "City"] key=item:
            link href="/" contextmenu=aim(item) contextPopover=`card-${e.id}` testId=item:
              text item
          column id=`card-${e.id}` popover="auto" role="menu" testId="root":
            button press=save popovertarget=`card-${e.id}` popovertargetaction="hide":
              image "symbol:heart"
              text "Save"
            button popovertarget=`inner-${e.id}` testId="opener":
              text "Collections"
            column id=`inner-${e.id}` popover="auto" role="menu" testId="inner":
              button role="menuitemcheckbox" aria-checked=(saved == aimed) press=save popovertarget=`inner-${e.id}` popovertargetaction="hide" testId="Trip":
                text "Trip"
"#;
    for mutation in [
        source.replace(
            "contextPopover=`card-${e.id}`",
            "contextPopover=`other-${e.id}`",
        ),
        source.replace(
            "button popovertarget=`inner-${e.id}`",
            "button popovertarget=`card-${e.id}`",
        ),
        source.replace("action=\"hide\"", "action=\"show\""),
    ] {
        let plan = contract::compile(&mutation).unwrap();
        let mut h = Host::new(&plan);
        h.apply(&Op::Open("/"));
        assert!(h.apply(&Op::Present).contains("UIKit requires"));
    }
    let plan = contract::compile(source).unwrap();
    let mut h = Host::new(&plan);
    let opened = h.apply(&Op::Open("/"));
    let taken = h.apply(&Op::Present);
    assert!(taken.starts_with("taken"), "{opened}, {taken}");
    let root = h.node("root");
    let opener = h.node("opener");
    let inner = h.node("inner");
    let trip = h.node("Trip");
    for (card, saved) in [
        ("Lake", false),
        ("Lake", true),
        ("City", false),
        ("Lake", true),
    ] {
        let id = h.node(card);
        assert_eq!(h.scene.row::<ContextMenu>(id).unwrap().0.target, root);
        assert_eq!(h.scene.row::<Invocation>(opener).unwrap().0.target, inner);
        let target = Target::new(
            h.scene.header.revision,
            id,
            h.scene.item(id).unwrap().node.generation,
        );
        assert_eq!(
            h.engine.post(Event::Native {
                target,
                kind: NativeEvent::Contextmenu,
                request: 0,
                value: String::new()
            }),
            Verdict::Queued
        );
        assert_eq!(h.engine.run(), Verdict::Accepted);
        let before = h.scene.header.revision;
        let applied = h.apply(&Op::Present);
        // A repeated aim needs no revision. The host still presents the menu.
        if h.scene.header.revision == before {
            assert_eq!(applied, "Ok(None) None");
            assert!(saved);
        } else {
            assert!(applied.starts_with("taken"), "{card} {saved} {applied}");
        }
        assert_eq!(
            h.scene.row::<Authored>(trip).unwrap().0.state & exact_scene::state::CHECKED != 0,
            saved
        );
        if card == "Lake" && !saved {
            h.apply(&Op::Press("Trip"));
            assert!(h.apply(&Op::Present).starts_with("taken"));
        }
    }
}
