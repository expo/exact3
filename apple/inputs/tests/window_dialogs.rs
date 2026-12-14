use super::*;

const PAGE: &str = r#"routes nav:
  home "/":
    collection "/collection/:id"
component App:
  action stay:
    nav = nav
  view:
    main navigationKey=`${top(nav).id}` navigationBack="back":
      for e in stack(nav) key=e.id:
        column navigationKey=`${e.id}`:
          if e.name == "home":
            text "Home"
          if e.name == "collection":
            Detail(entry=e.id, stay=stay)
component Detail:
  props:
    entry: number
    stay: action
  action ask:
    showModal(`confirm-${entry}`)
  view:
    header:
      button id="back" press=stay:
        text "Back"
      button press=ask destructive=true testId="trash":
        text "Delete"
      text "Collection" role="heading" aria-level=2
    dialog id=`confirm-${entry}` role="alertdialog" aria-label="Delete?" testId="alert":
      text "Are you sure?"
      button commandfor=`confirm-${entry}` command="close":
        text "Keep"
"#;

fn window(source: &str, initial: Option<&str>, open_default: bool) -> SelectedSession {
    let plan = contract::compile(source).unwrap().encode();
    let engine =
        exact_apple_session::core_engine(&plan, 3, Box::new(Measured), DEFAULT_VIEWPORT).unwrap();
    captured::prepare_window(engine, initial, open_default).unwrap()
}

fn node(session: &mut SelectedSession, test_id: &str) -> u32 {
    let Ok(Answered::Node(Some(id))) = session.engine().unwrap().sync(Question::Find {
        test_id: test_id.into(),
    }) else {
        panic!("missing {test_id}")
    };
    id
}

const ROUTE: &str = "/collection/1003";

#[test]
fn window_releases_a_header_dialog_once_with_its_revision() {
    let mut session = window(PAGE, Some(ROUTE), true);
    let h = session.take().unwrap().header;
    let ack = Acknowledgement::new(h.session, h.revision, h.generation);
    assert!(session
        .engine()
        .unwrap()
        .engine
        .acknowledge_dialogs(ack)
        .unwrap()
        .is_empty());
    let target = node(&mut session, "alert");
    let trash = node(&mut session, "trash");
    assert!(session.post(Event::Press { node: trash }));
    assert!(session.run());
    let h = session
        .take()
        .expect("opening the dialog alone publishes a revision")
        .header;
    let ack = Acknowledgement::new(h.session, h.revision, h.generation);
    let engine = &mut session.engine().unwrap().engine;
    let commands = engine.acknowledge_dialogs(ack).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].action, DialogAction::ShowModal);
    assert_eq!(commands[0].target, target);
    assert!(engine.acknowledge_dialogs(ack).unwrap().is_empty());
    assert!(session.take().is_none());
}

#[test]
fn deferred_window_honors_a_guard_without_modal_commands() {
    let (prefix, _) = PAGE.split_once("  action ask:").unwrap();
    let page = format!(
        r#"{prefix}  view:
    button id="back" press=stay:
      text "Back"
"#
    );
    let mut session = window(&page, None, false);
    assert!(session.take().is_none());
    session.engine().unwrap().open(ROUTE).unwrap();
    let revision = session.take().unwrap();
    assert!(revision
        .entries
        .iter()
        .max_by_key(|e| e.visit)
        .unwrap()
        .back_guarded());
    let h = revision.header;
    let ack = Acknowledgement::new(h.session, h.revision, h.generation);
    assert_eq!(
        session.engine().unwrap().acknowledge(ack),
        Verdict::Accepted
    );
    assert!(session.post(Event::Back));
    assert!(session.run());
    assert_eq!(session.engine().unwrap().url(), ROUTE);
}
