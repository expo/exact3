//! The session's own behaviour on a keypad's display: timers, scrolling, Back and what is
//! shown.
mod support;
use exact_linux::{After, Direction, Held, Host, Key};
use std::cell::Cell;
use std::rc::Rc;
use support::{key, text};

fn boot(source: &str) -> Host {
    support::boot(source, support::SMALL)
}

const TICKS: &str = r#"component App
  state ticks = 0
  task tick mount
    every(1000, step)
  action step
    ticks = ticks + 1
  view
    text `${ticks}` testId="ticks"
"#;

#[test]
fn a_timer_wakes_the_session_when_its_deadline_is_due() {
    let mut host = boot(TICKS);
    let clock = Rc::new(Cell::new(0.0));
    let read = clock.clone();
    host.lend_clock(Box::new(move || read.get())).unwrap();
    assert_eq!(host.deadline(), Some(1000.0));
    host.wake(999.0).unwrap();
    assert_eq!(
        text(&host, "ticks"),
        "0",
        "a wake before the deadline runs nothing"
    );
    assert!(!host.stale());
    clock.set(1000.0);
    host.wake(1000.0).unwrap();
    assert_eq!(text(&host, "ticks"), "1");
    assert!(host.stale(), "the tick is to be shown");
    host.frame().unwrap();
    assert_eq!(host.deadline(), Some(2000.0));
}

#[test]
fn a_page_with_no_timer_arms_no_wake() {
    let mut host = boot("component App\n  view\n    text \"Page\"\n");
    host.lend_clock(Box::new(|| 0.0)).unwrap();
    assert_eq!(host.deadline(), None);
}

/// Twelve rows in a port that shows three.
const ROWS: &str = r#"component App
  state picked = 0
  action pick(n: number)
    picked = n
  view
    column width="100%" height="100%"
      text `${picked}` testId="picked"
      scroll height=60 testId="port"
        for n in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12] key=n
          button press=pick(n) appearance="none" height=20 testId=`row-${n}`
            text `Row ${n}`
"#;

#[test]
fn the_focus_is_scrolled_into_its_port() {
    let mut host = boot(ROWS);
    for _ in 0..5 {
        key(&mut host, Key::Arrow(Direction::Down));
    }
    assert_eq!(host.focus(), host.find("row-5"));
    let shown = host.presented().unwrap();
    let port = shown.scrollers[0];
    assert_eq!(port.offset, 40.0, "rows three to five fill the port");
    let focused = shown
        .controls
        .iter()
        .find(|c| Some(c.node) == host.focus())
        .unwrap();
    assert_eq!(
        focused.rect.intersect(port.port),
        focused.rect,
        "the focus is inside the port"
    );
    key(&mut host, Key::Ok);
    assert_eq!(text(&host, "picked"), "5");
    for _ in 0..4 {
        key(&mut host, Key::Arrow(Direction::Up));
    }
    assert_eq!(host.focus(), host.find("row-1"));
    assert_eq!(host.presented().unwrap().scrollers[0].offset, 0.0);
}

#[test]
fn with_no_stop_the_arrows_scroll_the_page_a_line() {
    let mut host = boot(
        r#"component App
  view
    scroll height=40
      text "One two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty"
"#,
    );
    key(&mut host, Key::Arrow(Direction::Down));
    assert_eq!(host.presented().unwrap().scrollers[0].offset, 18.0);
    key(&mut host, Key::Arrow(Direction::Up));
    key(&mut host, Key::Arrow(Direction::Up));
    assert_eq!(
        host.presented().unwrap().scrollers[0].offset,
        0.0,
        "the top is the end"
    );
    assert!(
        !host.stale(),
        "an arrow that moves nothing asks for no frame"
    );
}

/// A key reaches what the presented frame shows: a button the session has mounted and
/// the display has not yet shown takes no key.
#[test]
fn a_button_not_yet_shown_takes_no_key() {
    let mut host = boot(
        r#"component App
  state open = false
  state fired = 0
  action reveal
    open = true
  action fire
    fired = fired + 1
  view
    column
      button press=reveal aria-keyshortcuts="x" appearance="none" testId="reveal"
        text "Reveal"
      if open
        button press=fire aria-keyshortcuts="b" appearance="none" testId="fire"
          text "Fire"
      text `${fired}` testId="fired"
"#,
    );
    host.key(Key::Named("x")).unwrap();
    assert!(host.find("fire").is_some(), "the button is mounted");
    host.key(Key::Named("b")).unwrap();
    assert_eq!(text(&host, "fired"), "0", "and not yet shown");
    host.frame().unwrap();
    host.key(Key::Named("b")).unwrap();
    assert_eq!(text(&host, "fired"), "1");
}

const DIALOG: &str = r##"component App
  state said = ""
  action ask
    showModal("sure")
  action yes
    said = "yes"
    close("sure")
  view
    column width="100%" height="100%" padding=8 gap=4
      text said testId="said"
      button press=ask appearance="none" border="1px solid #000000" padding="0 6px" testId="ask"
        text "Ask"
      dialog id="sure" width=160 padding=8 background-color="#ffffff" border="1px solid #000000"
        column gap=4
          text "Sure?"
          button press=yes appearance="none" border="1px solid #000000" padding="0 6px" testId="yes"
            text "Yes"
"##;

#[test]
fn an_open_dialog_takes_the_keys_and_back_and_escape_dismiss_it() {
    let mut host = boot(DIALOG);
    let page: Vec<u32> = host
        .presented()
        .unwrap()
        .controls
        .iter()
        .map(|c| c.node)
        .collect();
    assert_eq!(
        page,
        [host.find("ask").unwrap()],
        "a closed dialog shows nothing"
    );
    key(&mut host, Key::Arrow(Direction::Down));
    key(&mut host, Key::Ok);
    let open: Vec<u32> = host
        .presented()
        .unwrap()
        .controls
        .iter()
        .map(|c| c.node)
        .collect();
    assert_eq!(
        open,
        [host.find("yes").unwrap()],
        "the page behind takes no key"
    );
    let yes = host.presented().unwrap().controls[0].rect;
    assert_eq!(
        yes.x,
        256 - (yes.x + yes.w),
        "the dialog is centred: {yes:?}"
    );
    assert_eq!(
        key(&mut host, Key::Back),
        After::Stay,
        "Back dismisses the dialog"
    );
    assert_eq!(host.presented().unwrap().controls.len(), 1);
    assert_eq!(text(&host, "said"), "");
    host.set_focus(host.find("ask"));
    key(&mut host, Key::Ok);
    assert_eq!(key(&mut host, Key::Named("Escape")), After::Stay);
    assert_eq!(
        host.presented().unwrap().controls.len(),
        1,
        "Escape dismisses it too"
    );
    assert_eq!(
        key(&mut host, Key::Named("Escape")),
        After::Stay,
        "and with no dialog open it closes nothing"
    );
    host.set_focus(host.find("ask"));
    key(&mut host, Key::Ok);
    key(&mut host, Key::Arrow(Direction::Down));
    assert_eq!(host.focus(), host.find("yes"));
    key(&mut host, Key::Ok);
    assert_eq!(text(&host, "said"), "yes");
    assert_eq!(
        host.presented().unwrap().controls.len(),
        1,
        "the action closed it"
    );
}

/// Back with no step left in the app asks the system what to do: where the system takes
/// the app to the background the app stays in it, and where it takes it nowhere the app
/// ends. A keyboard's Back key leaves a window where it is and asks nothing.
#[test]
fn back_with_no_step_left_asks_the_system_to_leave() {
    let mut host = boot("component App\n  view\n    text \"Page\"\n");
    assert_eq!(key(&mut host, Key::Back), After::Leave, "no system to ask");
    let (takes, asked) = (Rc::new(Cell::new(true)), Rc::new(Cell::new(0)));
    let (system, count) = (takes.clone(), asked.clone());
    host.leave_with(Box::new(move || {
        count.set(count.get() + 1);
        system.get()
    }));
    assert_eq!(key(&mut host, Key::Back), After::Stay, "in the background");
    takes.set(false);
    assert_eq!(key(&mut host, Key::Back), After::Leave, "taken nowhere");
    let back = host.stroke("BrowserBack", Held::default(), false);
    assert_eq!(back, Ok(After::Stay));
    assert_eq!(asked.get(), 2);
}

/// The work of a frame (W10): the painter walks each node the scene holds once, however
/// many there are, and a frame is due only when the session changed.
#[test]
fn a_frame_visits_each_node_once() {
    for rows in [8usize, 64, 512] {
        let list: Vec<String> = (1..=rows).map(|n| n.to_string()).collect();
        let page = format!(
            "component App\n  view\n    scroll height=60\n      for n in [{}] key=n\n        text `Row ${{n}}`\n",
            list.join(", ")
        );
        let host = boot(&page);
        let nodes = host.snapshot().all_reading_order().len();
        assert_eq!(nodes, rows + 1);
        assert_eq!(host.stage().visited, nodes, "{rows} rows");
        assert!(!host.stale());
    }
}

/// A revision is acknowledged when its frame is presented. What the session changes
/// before that waits in the engine and arrives as one revision afterwards.
#[test]
fn changes_made_while_a_frame_is_on_its_way_arrive_after_it() {
    let mut host = boot(
        r#"component App
  state count = 0
  action add
    count = count + 1
  view
    column
      button press=add aria-keyshortcuts="x" appearance="none" testId="add"
        text "Add"
      text `${count}` testId="count"
"#,
    );
    host.key(Key::Named("x")).unwrap();
    assert_eq!(text(&host, "count"), "1");
    host.key(Key::Named("x")).unwrap();
    host.key(Key::Named("x")).unwrap();
    assert_eq!(
        text(&host, "count"),
        "1",
        "the frame of 1 is not yet presented"
    );
    host.frame().unwrap();
    assert_eq!(
        text(&host, "count"),
        "3",
        "both later presses, as one revision"
    );
    assert!(host.stale(), "which is to be shown");
    host.frame().unwrap();
    assert!(!host.stale());
}

/// An action may name a node that its own turn mounts. The host looks for the node once
/// the revision that holds it is applied, also when that waits for a frame.
#[test]
fn an_action_focuses_a_node_its_own_turn_mounts() {
    let page = r#"component App
  state count = 0
  state open = false
  action add
    count = count + 1
  action reveal
    open = true
    focus("late")
  view
    column
      button press=add aria-keyshortcuts="x" appearance="none" testId="add"
        text `${count}`
      button press=reveal aria-keyshortcuts="b" appearance="none" testId="reveal"
        text "Reveal"
      if open
        button id="late" press=add appearance="none"
          text "Late"
"#;
    let mut host = boot(page);
    host.key(Key::Named("b")).unwrap();
    assert!(host.focus().is_some() && host.focus() == host.find("late"));

    let mut host = boot(page);
    host.key(Key::Named("x")).unwrap();
    host.key(Key::Named("b")).unwrap();
    assert_eq!(
        host.focus(),
        None,
        "the frame before the node's revision is on its way"
    );
    host.frame().unwrap();
    assert!(host.focus().is_some() && host.focus() == host.find("late"));
}

/// A handheld's settings rows show a value between chevrons and change it with Left and
/// Right, and a row that is a switch changes with Ok. A page says both with a button and
/// its `keydown` handler, which keeps the arrows it uses from moving the focus.
#[test]
fn a_settings_row_changes_its_value_with_left_and_right() {
    let mut host = boot(
        r#"component App:
  state seconds = 10
  state sound = false
  action adjust(key: string):
    if key == "ArrowRight":
      seconds = seconds + 5
      preventDefault()
    if key == "ArrowLeft":
      seconds = max(5, seconds - 5)
      preventDefault()
  action toggle:
    sound = !sound
  view:
    column:
      button keydown=adjust appearance="none" height=20 testId="timeout":
        row width="100%" justify-content="space-between":
          text "Timeout"
          text `< ${seconds} sec >` testId="seconds"
      button press=toggle role="switch" aria-checked=sound appearance="none" height=20 testId="sound":
        row width="100%" justify-content="space-between":
          text "Sound"
          text (sound ? "< ON >" : "< OFF >") testId="state"
"#,
    );
    key(&mut host, Key::Arrow(Direction::Down));
    assert_eq!(host.focus(), host.find("timeout"));
    key(&mut host, Key::Arrow(Direction::Right));
    key(&mut host, Key::Arrow(Direction::Right));
    assert_eq!(text(&host, "seconds"), "< 20 sec >");
    for _ in 0..5 {
        key(&mut host, Key::Arrow(Direction::Left));
    }
    assert_eq!(
        text(&host, "seconds"),
        "< 5 sec >",
        "the value stops at its least"
    );
    assert_eq!(
        host.focus(),
        host.find("timeout"),
        "the arrows it used moved no focus"
    );
    key(&mut host, Key::Arrow(Direction::Down));
    assert_eq!(host.focus(), host.find("sound"));
    key(&mut host, Key::Ok);
    assert_eq!(text(&host, "state"), "< ON >");
}
