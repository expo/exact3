//! A wheel sample covers motion already waiting for this window (LLP 1197 D1).
use exact_windows::{dispatch, Host, Input};
use Input::*;

#[path = "../src/win32/wheel.rs"]
mod wheel;

fn list() -> Host {
    let rows = (0..200)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let source = r##"component App
  state picked = -1
  action pick(n: number)
    picked = n
  view
    list virtualized=true listStyle="none" estimated-item-height=24 width="100%" height="100%"
      for n in [ROWS] key=n
        button press=pick(n) height=24 width="100%" background-color="#123456" testId=`row-${n}`
          text `Row ${n} / ${picked}` testId=`label-${n}`
"##
    .replace("ROWS", &rows);
    let plan = contract::compile(&source).unwrap();
    let mut host = Host::boot(plan, "/", (), (), (180, 120)).unwrap();
    dispatch(&mut host, Expose, Ok).unwrap();
    host
}

fn offset(h: &Host) -> f32 {
    h.presented().unwrap().scrollers[0].offset
}

#[test]
fn seeded_jump_shows_only_the_settled_window_then_retargets_the_press() {
    let mut reference = list();
    let mut host = list();
    let step = || Wheel(20, 10, 96.);
    for _ in 0..32 {
        dispatch(&mut reference, step(), Ok).unwrap();
    }
    let expected = reference.presented().unwrap();
    assert_eq!(offset(&reference), 3072.);
    let mut events = (1..32).map(|_| step()).chain([Down(20, 10), Up(20, 10)]);
    let mut pending = None;
    let event = wheel::sample(&mut host, step(), &mut pending, || events.next()).unwrap();
    let mut frames = 0;
    dispatch(&mut host, event, |frame| {
        assert_eq!(frame.pixels.len(), expected.frame.pixels.len());
        assert!(
            frame.pixels == expected.frame.pixels,
            "blank or stale viewport"
        );
        frames += 1;
        Ok(frame)
    })
    .unwrap();
    assert_eq!(frames, 1);
    assert_eq!(offset(&host), offset(&reference));
    assert!(matches!(pending, Some(Down(20, 10))));
    for event in [pending.take().unwrap(), events.next().unwrap()] {
        dispatch(&mut host, event, Ok).unwrap();
    }
    for event in [Down(20, 10), Up(20, 10)] {
        dispatch(&mut reference, event, Ok).unwrap();
    }
    assert!(host.presented().unwrap().frame == reference.presented().unwrap().frame);
    assert_eq!(host.text("label-128").as_deref(), Some("Row 128 / 128"));
    assert!(events.next().is_none());
}

#[test]
fn seeded_reversal_cursor_move_and_close_keep_order() {
    let mut host = list();
    let mut queue = [
        Wheel(20, 10, 24.),
        Wheel(20, 10, -12.),
        Wheel(20, 11, -4.),
        Close,
    ]
    .into_iter();
    let mut pending = None;
    let mut input = Wheel(20, 10, 24.);
    for expected in [48., 36., 32.] {
        let event = wheel::sample(&mut host, input, &mut pending, || queue.next()).unwrap();
        dispatch(&mut host, event, Ok).unwrap();
        assert_eq!(offset(&host), expected);
        input = pending.take().unwrap();
    }
    assert!(matches!(input, Close));
    assert!(queue.next().is_none());
}

#[test]
fn seeded_fractional_turns_keep_rounding_and_bound_the_drain() {
    let mut host = list();
    dispatch(&mut host, Wheel(20, 10, 3072.), Ok).unwrap();
    let mut remaining = 100;
    let mut pending = None;
    let event = wheel::sample(&mut host, Wheel(20, 10, 0.4), &mut pending, || {
        remaining -= 1;
        Some(Wheel(20, 10, 0.4))
    })
    .unwrap();
    dispatch(&mut host, event, Ok).unwrap();
    assert_eq!(remaining, 37);
    let expected = (0..64).fold(3072_f32, |at, _| at + 0.4);
    assert_ne!(expected, 3072. + 64. * 0.4);
    assert_eq!(offset(&host), expected);
    assert!(pending.is_none());
}

#[test]
fn seeded_edge_stops_before_polling_again() {
    let mut host = list();
    let mut polls = 0;
    let event = wheel::sample(&mut host, Wheel(20, 10, 4000.), &mut None, || {
        polls += 1;
        assert_eq!(polls, 1);
        Some(Wheel(20, 10, 1000.))
    })
    .unwrap();
    dispatch(&mut host, event, Ok).unwrap();
    assert_eq!(offset(&host), 200. * 24. - 120.);
    let event = wheel::sample(&mut host, Wheel(20, 10, 1.), &mut None, || {
        panic!("past end")
    })
    .unwrap();
    dispatch(&mut host, event, |_| panic!("idle repaint")).unwrap();
}

#[test]
fn seeded_armed_deadline_and_unshown_resize_prevent_sampling() {
    let plan = contract::compile(
        r#"component App:
  state n = 0
  task count mount:
    every(8, tick)
  action tick():
    n = n + 1
  view:
    scroll(height=40):
      text(`Tick ${n}`, height=200)
"#,
    )
    .unwrap();
    let mut clocked = Host::boot(plan, "/", (), (), (180, 120)).unwrap();
    clocked.lend_clock(Box::new(|| 0.)).unwrap();
    dispatch(&mut clocked, Expose, Ok).unwrap();
    let deadline = clocked.deadline().unwrap();
    let mut resized = list();
    resized.resize((180, 144)).unwrap();
    for host in [&mut clocked, &mut resized] {
        let event = wheel::sample(host, Wheel(20, 10, 12.), &mut None, || {
            panic!("unexpected poll")
        })
        .unwrap();
        assert!(matches!(event, Wheel(20, 10, 12.)));
    }
    assert_eq!(clocked.deadline(), Some(deadline));
}
