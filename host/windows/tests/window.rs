use exact_windows::{dispatch, Frame, Held, Host, Input::*};

fn boot() -> Host {
    let plan = contract::compile(include_str!("tally.contract")).unwrap();
    Host::boot(
        exact_plan::Plan::decode(&plan.encode()).unwrap(),
        "/",
        (),
        (),
        (320, 240),
    )
    .unwrap()
}

#[test]
fn pointer_and_keyboard_reach_the_visible_controls() {
    let mut host = boot();
    let mut frames = Vec::new();
    let mut show = |frame: Frame| {
        frames.push(frame.clone());
        Ok(frame)
    };
    dispatch(&mut host, Expose, &mut show).unwrap();
    let button = host.presented().unwrap().controls[0].rect;
    let (x, y) = (button.x + 8, button.y + 8);
    dispatch(&mut host, Down(x, y), &mut show).unwrap();
    dispatch(&mut host, Up(x, y), &mut show).unwrap();
    assert_eq!(host.text("total").as_deref(), Some("Total: 1"));
    let added = host.presented().unwrap().frame.clone();
    dispatch(&mut host, Stroke("Enter", Held::default(), true), &mut show).unwrap();
    assert_eq!(host.text("total").as_deref(), Some("Total: 1"));
    dispatch(&mut host, Stroke("Tab", Held::default(), false), &mut show).unwrap();
    dispatch(
        &mut host,
        Stroke("Enter", Held::default(), false),
        &mut show,
    )
    .unwrap();
    assert_eq!(host.text("total").as_deref(), Some("Total: 0"));
    dispatch(&mut host, Size(640, 300), &mut show).unwrap();
    assert_eq!(frames.last().unwrap().width, 640);
    assert_ne!(frames[0], added);
}

#[test]
fn seeded_lost_capture_and_failed_present() {
    let mut host = boot();
    dispatch(&mut host, Expose, Ok).unwrap();
    let button = host.presented().unwrap().controls[0].rect;
    let (x, y) = (button.x + 8, button.y + 8);
    for input in [Down(x, y), Cancel, Up(x, y)] {
        dispatch(&mut host, input, Ok).unwrap();
    }
    assert_eq!(host.text("total").as_deref(), Some("Total: 0"));
    dispatch(&mut host, Size(320, 240), |_| panic!("idle repaint")).unwrap();
    let refused = dispatch(&mut host, Size(640, 300), |_| Err("lost surface".into()));
    assert_eq!(refused.unwrap_err(), "lost surface");
    assert_eq!(host.presented().unwrap().frame.width, 320);
    assert!(host.stale());
}

#[test]
fn wheel_retargets_the_same_pixel_and_expose_replays_the_last_frame() {
    let plan = contract::compile(
        r#"component App
  state picked = 0
  action setRow(n: number)
    picked = n
  view
    column
      text `Selected: ${picked}` testId="picked"
      scroll height=80
        for n in [1, 2, 3, 4, 5, 6] key=n
          button `Item ${n}` height=40 press=setRow(n)
"#,
    )
    .unwrap();
    let mut host = Host::boot(plan, "/", (), (), (320, 240)).unwrap();
    dispatch(&mut host, Expose, Ok).unwrap();
    let first = host.presented().unwrap().controls[0].rect;
    let (x, y) = (first.x + 10, first.y + 10);
    for event in [Wheel(x, y, 40.0), Down(x, y), Up(x, y)] {
        dispatch(&mut host, event, Ok).unwrap();
    }
    assert_eq!(host.text("picked").as_deref(), Some("Selected: 2"));
    let expected = host.presented().unwrap().frame.clone();
    let mut replay = None;
    dispatch(&mut host, Expose, |frame| {
        replay = Some(frame.clone());
        Ok(frame)
    })
    .unwrap();
    assert_eq!(replay.as_ref(), Some(&expected));
    assert!(!dispatch(&mut host, Close, |_| panic!("paint on exit")).unwrap());
}

#[test]
fn editable_pages_are_refused_before_presentation() {
    let plan = contract::compile(
        r#"component App
  state name = ""
  action rename(v: string)
    name = v
  view
    input value=name input=rename aria-label="Name"
"#,
    )
    .unwrap();
    let mut host = Host::boot(plan, "/", (), (), (320, 240)).unwrap();
    let error = dispatch(&mut host, Expose, |_| panic!("unsupported editor")).unwrap_err();
    assert!(error.contains("text services"));
    assert!(host.presented().is_none());
}
