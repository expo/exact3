use super::*;
use crate::{app_create, boot::Measured};
use exact_engine_api::{Engine, Metrics, Platform};
use exact_scene::{flag, Text};
use std::sync::mpsc::{self, channel, Receiver};
use std::time::{Duration, Instant};

const CORE_LINKS: Links = Links {
    routes: None,
    data: None,
    fetches: None,
    ..exact_core_link::DYNAMIC
};

const DEADLINE: Duration = Duration::from_secs(2);
const VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 720.,
    font: 17.,
};

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Work {
    pub drains: usize,
    pub applies: usize,
    pub settlements: usize,
    pub posts: usize,
}

pub(super) fn count(n: &mut usize) {
    *n += 1;
}

fn app(rows: usize) -> Arc<App> {
    let source = format!(
        "component Counter\n  state count = 0\n  action inc\n    count = count + 1\n  view\n    column\n      button \"Add\" press=inc\n      text `Count: ${{count}}`\n      for row in range({rows}) key=row\n        text `Row ${{row}}`\n"
    );
    let bytes = contract::compile(&source).unwrap().encode();
    app_create(&bytes, "files".into(), "cache".into()).unwrap()
}

fn counter(rows: usize) -> (Session, Receiver<()>) {
    let app = app(rows);
    let (wake, wakes) = channel();
    let session = session_create(
        &app,
        CORE_LINKS,
        17,
        390.,
        720.,
        1.,
        1.,
        [0; 24],
        move || {
            let _ = wake.send(());
        },
    )
    .unwrap();
    wakes.recv_timeout(DEADLINE).unwrap();
    (session, wakes)
}

fn present(s: &mut Session) -> Loan {
    session_drain(s).unwrap().revision.unwrap().unwrap()
}

fn acknowledge(s: &mut Session, loan: Loan) {
    let h = loan.header;
    session_acknowledge(s, loan.ticket, h.revision, h.generation, 1, true).unwrap();
}

fn node(s: &Session) -> u32 {
    s.state
        .as_ref()
        .unwrap()
        .live
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|row| row.flags & flag::PRESSABLE != 0)
        .unwrap()
        .node
}

fn press(s: &mut Session, node: u32) {
    let [a, b, c, d] = node.to_le_bytes();
    session_post_input(s, &[0, a, b, c, d]).unwrap();
}

fn text(s: &Session, needle: &str) -> bool {
    let state = s.state.as_ref().unwrap();
    state
        .live
        .as_ref()
        .unwrap()
        .texts
        .iter()
        .any(|row| state.snapshot.row::<Text>(row.node).unwrap().1 == needle)
}

fn wrong_base(receive: impl FnOnce(&mut State, Published<exact_core_engine::Capability>) -> Drain) {
    let (mut s, wakes) = counter(8);
    let first = present(&mut s);
    let node = node(&s);
    acknowledge(&mut s, first);
    press(&mut s, node);
    wakes.recv_timeout(DEADLINE).unwrap();
    let held = present(&mut s);
    acknowledge(&mut s, held);
    press(&mut s, node);
    wakes.recv_timeout(DEADLINE).unwrap();

    let state = s.open().unwrap();
    let mut published = state.worker.drain();
    let delta = published.revision.as_mut().unwrap().as_mut().unwrap();
    assert_eq!(delta.header.whole, 0);
    assert_eq!(delta.header.base, held.header.revision);
    assert!(delta.header.revision > held.header.revision);
    delta.header.base = first.header.revision;
    let ticket = state.ticket(delta.header.revision);
    let reason = receive(state, published)
        .revision
        .expect_err("an unvalidated revision reached the host");
    assert!(reason.contains("does not follow the held"), "{reason}");
    assert_eq!(
        s.open().unwrap().snapshot.header.revision,
        held.header.revision
    );
    assert!(session_revision(&s, ticket).is_err());
    wakes.recv_timeout(DEADLINE).unwrap();
    let whole = present(&mut s);
    assert_eq!(whole.header.whole, 1);
    assert!(text(&s, "Count: 2"));
}

#[test]
fn a_wrong_base_publishes_no_ranges_and_recovers_whole() {
    wrong_base(State::receive);
}

#[test]
#[should_panic(expected = "an unvalidated revision reached the host")]
fn seeded_ranges_are_pinned_before_validation() {
    wrong_base(|state, published| {
        let revision = published.revision.unwrap().unwrap();
        let header = revision.header;
        state.live = Some(revision);
        Drain {
            revision: Ok(Some(Loan {
                header,
                ticket: state.ticket(header.revision),
            })),
            notifications: published.notifications,
        }
    });
}

fn take_keeps_the_live_revision(take: impl FnOnce(&mut State, Revision) -> Result<Loan, String>) {
    let (mut s, _) = counter(8);
    let first = present(&mut s);
    let state = s.open().unwrap();
    let mut second = state.live.as_ref().unwrap().clone();
    second.header.revision += 1;
    assert!(
        take(state, second).is_err(),
        "a second revision displaced the live ranges"
    );
    assert!(session_revision(&s, first.ticket).is_ok());
}

#[test]
fn second_candidate_cannot_displace_live_ranges() {
    take_keeps_the_live_revision(State::present);
}

#[test]
#[should_panic(expected = "a second revision displaced the live ranges")]
fn seeded_an_unacknowledged_second_take() {
    take_keeps_the_live_revision(|state, revision| {
        state.live = None;
        state.present(revision)
    });
}

fn proportional(drain: impl Fn(&mut Session) -> Drain) {
    // At each retained size, one press has one post, one wake and one apply.
    // Settling that publication is one post and causes no wake or second apply.
    for retained in [8, 64] {
        let (mut s, wakes) = counter(retained);
        let first = present(&mut s);
        let node = node(&s);
        assert!(text(&s, &format!("Row {}", retained - 1)));
        acknowledge(&mut s, first);
        s.open().unwrap().worker.turns(0).unwrap();
        s.open().unwrap().work = Work::default();
        let start = Instant::now();
        press(&mut s, node);
        wakes.recv_timeout(DEADLINE).unwrap();
        let changed = drain(&mut s).revision.unwrap().unwrap();
        assert!(text(&s, "Count: 1"));
        acknowledge(&mut s, changed);
        check_turn_work(&mut s, &wakes, "press", retained, start);
        assert!(session_drain(&mut s).unwrap().revision.unwrap().is_none());
    }
}

fn check_turn_work(
    s: &mut Session,
    wakes: &Receiver<()>,
    operation: &str,
    rows: usize,
    start: Instant,
) {
    let state = s.open().unwrap();
    state.worker.turns(0).unwrap();
    assert!(
        wakes.try_recv().is_err(),
        "one {operation} woke more than once"
    );
    let work = &state.work;
    println!(
        "{operation} at {rows} retained rows, 1 wake, {work:?}: {:?}",
        start.elapsed()
    );
    assert_eq!(
        *work,
        Work {
            drains: 1,
            applies: 1,
            settlements: 1,
            posts: 1
        },
        "one {operation} exceeded its facade work bound"
    );
}

#[test]
fn one_press_has_bounded_facade_work_at_two_retained_sizes() {
    proportional(|s| session_drain(s).unwrap());
}

#[test]
#[should_panic(expected = "one press exceeded its facade work bound")]
fn seeded_an_extra_drain_for_one_wake() {
    proportional(|s| {
        let batch = session_drain(s).unwrap();
        session_drain(s).unwrap();
        batch
    });
}

#[test]
fn a_full_input_window_still_admits_settlement() {
    // Hold the worker at its first wake so its queue cannot make room during admission.
    let (wake, wakes) = channel();
    let (release, resume) = channel();
    let resume = Mutex::new(Some(resume));
    let app = app(8);
    let mut s = session_create(
        &app,
        CORE_LINKS,
        17,
        390.,
        720.,
        1.,
        1.,
        [0; 24],
        move || {
            let _ = wake.send(());
            if let Some(resume) = resume.lock().unwrap().take() {
                resume.recv_timeout(DEADLINE).unwrap();
            }
        },
    )
    .unwrap();
    wakes.recv_timeout(DEADLINE).unwrap();
    let shown = present(&mut s);
    let target = node(&s);
    for _ in 0..INPUT_CAPACITY {
        press(&mut s, target);
    }
    assert!(session_post_input(&mut s, &[1])
        .unwrap_err()
        .contains("QueueFull"));
    acknowledge(&mut s, shown);
    release.send(()).unwrap();
    s.open().unwrap().worker.turns(0).unwrap();
    let batch = session_drain(&mut s).unwrap();
    assert_eq!(batch.notifications.len(), INPUT_CAPACITY + 1);
    assert!(batch.revision.unwrap().is_some());
    assert!(text(&s, "Count: 64"));
}

#[test]
fn boot_and_input_measure_on_the_engine_thread() {
    struct Track(mpsc::Sender<ThreadId>);
    impl Platform for Track {
        fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
            let _ = self.0.send(thread::current().id());
            Measured.measure(text, size, width)
        }
    }
    let app = app(8);
    let (wake, wakes) = channel();
    let (measure, measures) = channel();
    let mut s = Session::start(
        move || {
            Boot::from_product::<true, true, { u32::MAX }>(
                &app,
                CORE_LINKS,
                17,
                VIEWPORT,
                Track(measure),
            )
        },
        move || {
            let _ = wake.send(thread::current().id());
        },
    )
    .unwrap();
    let worker = wakes.recv_timeout(DEADLINE).unwrap();
    assert_ne!(worker, thread::current().id());
    assert_eq!(measures.recv_timeout(DEADLINE), Ok(worker));
    assert!(measures.try_iter().all(|thread| thread == worker));
    let first = present(&mut s);
    let target = node(&s);
    acknowledge(&mut s, first);
    press(&mut s, target);
    assert_eq!(wakes.recv_timeout(DEADLINE), Ok(worker));
    assert_eq!(measures.recv_timeout(DEADLINE), Ok(worker));
    assert!(measures.try_iter().all(|thread| thread == worker));
    present(&mut s);
    assert!(text(&s, "Count: 1"));
}

#[test]
fn destroy_returns_while_boot_is_still_on_the_worker() {
    let app = app(8);
    let (boot, booting) = channel();
    let (resume, wait) = channel();
    let (wake, wakes) = channel();
    let mut s = Session::start(
        move || {
            boot.send(()).unwrap();
            wait.recv_timeout(DEADLINE)
                .expect("destroy waited for the engine");
            Boot::from_product::<true, true, { u32::MAX }>(&app, CORE_LINKS, 17, VIEWPORT, Measured)
        },
        move || {
            let _ = wake.send(());
        },
    )
    .unwrap();
    booting.recv_timeout(DEADLINE).unwrap();
    session_destroy(&mut s).unwrap();
    resume.send(()).unwrap();
    assert_eq!(
        wakes.recv_timeout(DEADLINE),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}

#[test]
fn unsupported_boot_refuses_without_exposing_a_revision() {
    let app = app(8);
    let (wake, wakes) = channel();
    let mut s = session_create(
        &app,
        CORE_LINKS,
        0,
        390.,
        720.,
        1.,
        1.,
        [0; 24],
        move || {
            let _ = wake.send(());
        },
    )
    .unwrap();
    wakes.recv_timeout(DEADLINE).unwrap();
    let first = session_drain(&mut s).unwrap();
    assert!(first.revision.unwrap_err().contains("session"));
    assert!(session_revision(&s, 1).is_err());
    assert!(session_drain(&mut s).unwrap().revision.unwrap().is_none());
}

#[test]
fn binary_back_returns_to_the_previous_route() {
    for rows in [8, 64] {
        binary_back_at(rows);
    }
}

fn binary_back_at(rows: usize) {
    let source = format!(
        r#"
routes nav
  home "/"
    details "/details"
component App
  action follow
    nav = push(nav, "/details")
  view
    column
      button "Details" press=follow
      text top(nav).url
      for row in range({rows}) key=row
        text `Row ${{row}}`
"#
    );
    let bytes = contract::compile(&source).unwrap().encode();
    let app = app_create(&bytes, "files".into(), "cache".into()).unwrap();
    let mut core =
        Boot::from_product::<true, true, { u32::MAX }>(&app, CORE_LINKS, 17, VIEWPORT, Measured);
    let refusal = core
        .take_revision()
        .err()
        .expect("boot selected a router the product omitted");
    assert!(refusal.contains("route"), "{refusal}");

    let links = Links {
        routes: Some(exact_core_plan::ROUTES),
        ..CORE_LINKS
    };
    let (wake, wakes) = channel();
    let mut s = session_create(&app, links, 17, 390., 720., 1., 1., [0; 24], move || {
        let _ = wake.send(());
    })
    .unwrap();
    wakes.recv_timeout(DEADLINE).unwrap();
    let home = present(&mut s);
    assert!(text(&s, "/"));
    assert!(text(&s, &format!("Row {}", rows - 1)));
    let button = node(&s);
    acknowledge(&mut s, home);
    press(&mut s, button);
    wakes.recv_timeout(DEADLINE).unwrap();
    let details = present(&mut s);
    assert!(text(&s, "/details"));

    acknowledge(&mut s, details);
    s.open().unwrap().worker.turns(0).unwrap();
    s.open().unwrap().work = Work::default();
    let start = Instant::now();
    let back = session_post_input(&mut s, &[1]).unwrap();
    wakes.recv_timeout(DEADLINE).unwrap();
    let returned = session_drain(&mut s).unwrap();
    assert!(returned.notifications.iter().any(|note| matches!(note,
        Notification::Verdict { sequence, verdict: Verdict::Accepted } if *sequence == back)));
    assert!(text(&s, "/"));
    acknowledge(&mut s, returned.revision.unwrap().unwrap());
    check_turn_work(&mut s, &wakes, "back", rows, start);
}

#[test]
fn header_range_excludes_only_its_trailing_padding() {
    let mut revision = Revision::default();
    revision.header.revision = 42;
    let view = RevisionView(&revision);
    let header = view.header();
    assert_eq!(header.byte_len, 48);
    assert_eq!(header.address, (&raw const revision.header).cast());
    assert_eq!(unsafe { header.address.cast::<u64>().add(1).read() }, 42);
}

#[test]
fn every_generated_side_table_exposes_its_native_byte_length() {
    use exact_scene::{each_side, Array, Side, Visit};
    struct Tables;

    impl Visit for Tables {
        fn side<R: Side>(&mut self) {
            let mut r = Revision::default();
            let rows = R::rows_mut(&mut r);
            rows.resize(2, R::default());
            let expected = rows.as_ptr().cast();
            let view = RevisionView(&r);
            let ranges: Vec<_> = Array::SPELLINGS
                .split(' ')
                .filter_map(Array::named)
                .map(|array| view.array(array))
                .filter(|range| range.byte_len != 0)
                .collect();
            assert_eq!(ranges.len(), 1, "{:?}", R::TABLE);
            assert_eq!(ranges[0].address, expected);
            assert_eq!(ranges[0].byte_len, r.size() - size_of::<Header>());
        }
    }

    each_side(&mut Tables);
}

#[test]
fn sixty_fifth_completed_quiet_press_is_admitted_and_all_verdicts_arrive() {
    let source = include_str!("../../tests/fixtures/static-text.contract");
    let bytes = contract::compile(source).unwrap().encode();
    let static_text = app_create(&bytes, "files".into(), "cache".into()).unwrap();
    quiet_presses(&static_text, 0);
    for retained in [8, 64] {
        quiet_presses(&app(retained), retained);
    }
}

fn quiet_presses(app: &Arc<App>, retained: usize) {
    // All 65 completed inputs admit one post each, without wake, drain or apply.
    let (wake, wakes) = channel();
    let mut s = session_create(
        app,
        CORE_LINKS,
        17,
        390.,
        720.,
        1.,
        1.,
        [0; 24],
        move || {
            let _ = wake.send(());
        },
    )
    .unwrap();
    wakes.recv_timeout(DEADLINE).unwrap();
    let first = present(&mut s);
    let target = s
        .open()
        .unwrap()
        .live
        .as_ref()
        .unwrap()
        .texts
        .last()
        .unwrap()
        .node;
    acknowledge(&mut s, first);
    s.open().unwrap().worker.turns(0).unwrap();
    assert_eq!(session_drain(&mut s).unwrap().notifications.len(), 1);
    s.open().unwrap().work = Work::default();
    let [a, b, c, d] = target.to_le_bytes();
    let start = Instant::now();
    let pressed: Vec<_> = (0..=INPUT_CAPACITY)
        .map(|_| {
            let sequence = session_post_input(&mut s, &[0, a, b, c, d])
                .expect("an idle worker must admit quiet input");
            s.open().unwrap().worker.turns(0).unwrap();
            sequence
        })
        .collect();
    assert_eq!(wakes.try_recv(), Err(mpsc::TryRecvError::Empty));
    let state = s.open().unwrap();
    assert_eq!(
        state.work,
        Work {
            posts: 65,
            ..Work::default()
        }
    );
    println!(
        "65 quiet presses at {retained} retained rows, 0 wakes, {:?}: {:?}",
        state.work,
        start.elapsed()
    );
    let drained = session_drain(&mut s).unwrap();
    assert!(drained.revision.unwrap().is_none());
    assert_eq!(drained.notifications.len(), pressed.len());
    for (notice, pressed) in drained.notifications.iter().zip(pressed) {
        assert!(
            matches!(notice, Notification::Verdict { sequence, verdict: Verdict::Dropped }
            if *sequence == pressed)
        );
    }
}
