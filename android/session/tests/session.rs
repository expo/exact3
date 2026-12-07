use exact_android_session::*;
use exact_core_plan::Links;
use exact_engine_api::Verdict;
use exact_engine_worker::{Notification, Sequence};
use exact_scene::{flag, Array, Node, Text};
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(200);
const DEADLINE: Duration = Duration::from_secs(2);
const HELLO: &str = "../../apps/hello/app.contract";
const COUNTER: &str = "../../semantics/corpus/counter.contract";

struct Host {
    session: Session,
    wakes: mpsc::Receiver<ThreadId>,
    exit: mpsc::Receiver<()>,
}

struct Exit(mpsc::Sender<()>);

impl Drop for Exit {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

fn app(path: &str) -> Arc<App> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
    let bytes = contract::compile_path(&path).unwrap().encode();
    app_create(&bytes, "files".into(), "cache".into()).unwrap()
}

fn host(path: &str, id: u64) -> Host {
    host_and_wake(path, id).0
}

fn host_and_wake(path: &str, id: u64) -> (Host, mpsc::Sender<ThreadId>) {
    host_with_wake(path, id, || {})
}

fn host_with_wake(
    path: &str,
    id: u64,
    queued: impl Fn() + Send + Sync + 'static,
) -> (Host, mpsc::Sender<ThreadId>) {
    let (wake, wakes) = mpsc::channel();
    let send = wake.clone();
    let (exited, exit) = mpsc::channel();
    let signal = Exit(exited);
    let app = app(path);
    let session = session_create(
        &app,
        Links {
            routes: None,
            data: None,
            fetches: None,
            ..exact_core_link::DYNAMIC
        },
        id,
        780.,
        1440.,
        2.,
        1.,
        [0; 24],
        move || {
            let _ = &signal;
            let _ = wake.send(thread::current().id());
            queued();
        },
    )
    .unwrap();
    app_destroy(app);
    (
        Host {
            session,
            wakes,
            exit,
        },
        send,
    )
}

fn present(session: &mut Session) -> Loan {
    session_drain(session).unwrap().revision.unwrap().unwrap()
}

fn settle(session: &mut Session, shown: Loan, ok: bool) -> Sequence {
    let h = shown.header;
    session_acknowledge(session, shown.ticket, h.revision, h.generation, 32, ok).unwrap()
}

fn records<T: Copy>(range: BorrowedRange<'_>) -> Vec<T> {
    assert_eq!(range.byte_len % size_of::<T>(), 0);
    (0..range.byte_len / size_of::<T>())
        .map(|i| unsafe { range.address.cast::<T>().add(i).read() })
        .collect()
}

fn rows(session: &Session, shown: Loan) -> Vec<(u32, String)> {
    let view = session_revision(session, shown.ticket).unwrap();
    let utf8: Vec<u8> = records(view.array(Array::Utf8));
    records::<Text>(view.array(Array::Texts))
        .iter()
        .map(|r| {
            let from = r.text_offset as usize;
            let to = from + r.text_count as usize;
            (r.node, std::str::from_utf8(&utf8[from..to]).unwrap().into())
        })
        .collect()
}

fn expect_verdict(notes: &[Notification], sequence: Sequence, verdict: Verdict) {
    assert!(
        notes.iter().any(|n| matches!(n, Notification::Verdict {
            sequence: got, verdict: v,
        } if *got == sequence && *v == verdict)),
        "missing verdict {sequence} {verdict:?} in {notes:?}"
    );
}

fn press(session: &mut Session, node: u32) -> Sequence {
    let [a, b, c, d] = node.to_le_bytes();
    session_post_input(session, &[0, a, b, c, d]).unwrap()
}

#[test]
fn hello_presents_once_and_quiet_input_still_leaves_ordered_verdicts() {
    let mut host = host(HELLO, 7);
    let worker = host.wakes.recv_timeout(DEADLINE).unwrap();
    assert_ne!(worker, thread::current().id());
    let shown = present(&mut host.session);
    assert_eq!((shown.header.session, shown.header.whole), (7, 1));
    let [(node, text)] = rows(&host.session, shown).try_into().unwrap();
    assert_eq!(text, "Hello world");
    let ack = settle(&mut host.session, shown, true);
    assert_eq!(
        host.wakes.recv_timeout(QUIET),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    let drained = session_drain(&mut host.session).unwrap();
    assert!(drained.revision.unwrap().is_none());
    expect_verdict(&drained.notifications, ack, Verdict::Accepted);

    quiet_press(&mut host, node, press);
}

fn quiet_press(host: &mut Host, node: u32, post: impl FnOnce(&mut Session, u32) -> Sequence) {
    let posted = post(&mut host.session, node);
    assert_eq!(
        host.wakes.recv_timeout(QUIET),
        Err(mpsc::RecvTimeoutError::Timeout),
        "pressing a quiet node woke the host"
    );
    let drained = session_drain(&mut host.session).unwrap();
    assert!(drained.revision.unwrap().is_none());
    expect_verdict(&drained.notifications, posted, Verdict::Dropped);
}

#[test]
#[should_panic(expected = "pressing a quiet node woke the host")]
fn seeded_a_quiet_turn_wakes() {
    let (mut host, wake) = host_and_wake(HELLO, 7);
    let worker = host.wakes.recv_timeout(DEADLINE).unwrap();
    let shown = present(&mut host.session);
    let [(node, _)] = rows(&host.session, shown).try_into().unwrap();
    settle(&mut host.session, shown, true);
    quiet_press(&mut host, node, |session, node| {
        let sequence = press(session, node);
        wake.send(worker).unwrap();
        sequence
    });
}

fn counter_node(session: &Session, shown: Loan) -> u32 {
    let view = session_revision(session, shown.ticket).unwrap();
    records::<Node>(view.array(Array::Nodes))
        .into_iter()
        .find(|row| row.flags & flag::PRESSABLE != 0)
        .unwrap()
        .node
}

fn assert_text(rows: &[(u32, String)], expected: &str) {
    assert!(
        rows.iter().any(|(_, text)| text == expected),
        "missing {expected} in {rows:?}"
    );
}

fn check_first_screens(hello: &[(u32, String)], counter: &[(u32, String)]) {
    assert_text(hello, "Hello world");
    assert!(
        counter.iter().any(|(_, text)| text == "hi: 0 (0)"),
        "the second session did not show its own app"
    );
}

fn two_apps_present_independently(
    read_second: impl FnOnce(&Session, Loan, &Session, Loan) -> Vec<(u32, String)>,
) {
    let mut hello = host(HELLO, 7);
    let mut counter = host(COUNTER, 7);
    hello.wakes.recv_timeout(DEADLINE).unwrap();
    counter.wakes.recv_timeout(DEADLINE).unwrap();
    let h = present(&mut hello.session);
    let c = present(&mut counter.session);
    check_first_screens(
        &rows(&hello.session, h),
        &read_second(&hello.session, h, &counter.session, c),
    );
    let node = counter_node(&counter.session, c);
    settle(&mut hello.session, h, true);
    let ack = settle(&mut counter.session, c, true);

    let turn = press(&mut counter.session, node);
    counter.wakes.recv_timeout(DEADLINE).unwrap();
    let drained = session_drain(&mut counter.session).unwrap();
    expect_verdict(&drained.notifications, ack, Verdict::Accepted);
    expect_verdict(&drained.notifications, turn, Verdict::Accepted);
    let shown = drained.revision.unwrap().unwrap();
    assert_eq!(shown.header.base, c.header.revision);
    assert_text(&rows(&counter.session, shown), "hi: 1 (2)");
    assert!(session_drain(&mut hello.session)
        .unwrap()
        .revision
        .unwrap()
        .is_none());
    assert_eq!(
        counter.wakes.recv_timeout(QUIET),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    session_destroy(&mut hello.session).unwrap();
    assert_eq!(hello.exit.recv_timeout(DEADLINE), Ok(()));

    settle(&mut counter.session, shown, true);
    press(&mut counter.session, node);
    counter.wakes.recv_timeout(DEADLINE).unwrap();
    let shown = present(&mut counter.session);
    assert_text(&rows(&counter.session, shown), "hi: 2 (4)");
}

#[test]
fn two_apps_present_independently_and_the_counter_survives_hello() {
    two_apps_present_independently(|_, _, second, shown| rows(second, shown));
}

#[test]
#[should_panic(expected = "the second session did not show its own app")]
fn seeded_a_static_session_serves_both_handles() {
    two_apps_present_independently(|first, shown, _, _| rows(first, shown));
}

#[test]
fn swapping_tickets_leaves_both_loans_readable() {
    let mut hello = host(HELLO, 7);
    let mut counter = host(COUNTER, 7);
    hello.wakes.recv_timeout(DEADLINE).unwrap();
    counter.wakes.recv_timeout(DEADLINE).unwrap();
    let h = present(&mut hello.session);
    let c = present(&mut counter.session);
    assert_eq!(h.header.revision, c.header.revision);
    for (session, ticket, own, text) in [
        (&mut hello.session, c.ticket, h, "Hello world"),
        (&mut counter.session, h.ticket, c, "hi: 0 (0)"),
    ] {
        assert!(
            session_acknowledge(
                session,
                ticket,
                own.header.revision,
                own.header.generation,
                0,
                true
            )
            .is_err(),
            "another session settled this loan"
        );
        assert_text(&rows(session, own), text);
        settle(session, own, true);
    }
}

#[test]
fn stale_and_duplicate_acknowledgements_leave_the_live_revision_readable() {
    let mut host = host(COUNTER, 3);
    host.wakes.recv_timeout(DEADLINE).unwrap();
    let first = present(&mut host.session);
    let node = counter_node(&host.session, first);
    press(&mut host.session, node);
    assert!(session_drain(&mut host.session)
        .unwrap()
        .revision
        .unwrap()
        .is_none());
    let h = first.header;
    for (handle, revision, generation) in [
        (first.ticket ^ 1, h.revision, h.generation),
        (first.ticket, h.revision + 1, h.generation),
        (first.ticket, h.revision, h.generation + 1),
    ] {
        assert!(
            session_acknowledge(&mut host.session, handle, revision, generation, 0, false).is_err()
        );
        assert_text(&rows(&host.session, first), "hi: 0 (0)");
    }
    press(&mut host.session, node);
    settle(&mut host.session, first, true);
    assert!(session_revision(&host.session, first.ticket).is_err());
    host.wakes.recv_timeout(DEADLINE).unwrap();
    let next = present(&mut host.session);
    assert_text(&rows(&host.session, next), "hi: 2 (4)");
    assert!(session_acknowledge(
        &mut host.session,
        first.ticket,
        h.revision,
        h.generation,
        0,
        true
    )
    .is_err());
    assert_text(&rows(&host.session, next), "hi: 2 (4)");
}

#[test]
fn native_refusal_releases_the_ranges_and_resends_the_same_state_whole() {
    let mut host = host(COUNTER, 4);
    host.wakes.recv_timeout(DEADLINE).unwrap();
    let first = present(&mut host.session);
    let node = counter_node(&host.session, first);
    settle(&mut host.session, first, true);
    press(&mut host.session, node);
    host.wakes.recv_timeout(DEADLINE).unwrap();
    let delta = present(&mut host.session);
    let changed = rows(&host.session, delta);
    assert_eq!(delta.header.whole, 0);
    let refused = settle(&mut host.session, delta, false);
    assert!(session_revision(&host.session, delta.ticket).is_err());
    let [a, b, c, d] = node.to_le_bytes();
    let press = [0, a, b, c, d];
    assert!(
        session_post_input(&mut host.session, &press).is_err(),
        "targeted input used a revision the host refused"
    );
    host.wakes.recv_timeout(DEADLINE).unwrap();
    let recovered = session_drain(&mut host.session).unwrap();
    expect_verdict(&recovered.notifications, refused, Verdict::Accepted);
    let whole = recovered.revision.unwrap().unwrap();
    assert_eq!(whole.header.whole, 1);
    let texts = rows(&host.session, whole);
    assert!(changed.iter().all(|row| texts.contains(row)));
    assert_text(&texts, "hi: 1 (2)");
    assert!(session_post_input(&mut host.session, &press).is_err());
    settle(&mut host.session, whole, true);
    session_post_input(&mut host.session, &press).unwrap();
    host.wakes.recv_timeout(DEADLINE).unwrap();
    let changed = present(&mut host.session);
    assert_text(&rows(&host.session, changed), "hi: 2 (4)");
}

#[test]
fn session_snapshot_rejects_access_from_another_thread() {
    let mut host = host(HELLO, 5);
    host.wakes.recv_timeout(DEADLINE).unwrap();
    thread::scope(|scope| {
        let main = &mut host.session;
        scope
            .spawn(|| {
                assert!(session_drain(main)
                    .err()
                    .unwrap()
                    .contains("creating thread"));
            })
            .join()
            .unwrap();
    });
    let shown = present(&mut host.session);
    assert_text(&rows(&host.session, shown), "Hello world");
}

#[test]
fn destroy_releases_the_engine_and_its_wake_and_never_calls_back() {
    let (queued, completed) = mpsc::channel();
    let (mut host, send) = host_with_wake(COUNTER, 8, move || {
        let _ = queued.send(());
    });
    drop(send);
    host.wakes.recv_timeout(DEADLINE).unwrap();
    completed.recv_timeout(DEADLINE).unwrap();
    let shown = present(&mut host.session);
    let node = counter_node(&host.session, shown);
    settle(&mut host.session, shown, true);
    press(&mut host.session, node);
    // A real callback has queued a message before teardown. Its wake may still be in flight.
    completed.recv_timeout(DEADLINE).unwrap();
    let before = Instant::now();
    session_destroy(&mut host.session).unwrap();
    while host.wakes.try_recv().is_ok() {}
    assert!(session_revision(&host.session, shown.ticket).is_err());
    assert_eq!(
        host.exit
            .recv_timeout(DEADLINE.saturating_sub(before.elapsed())),
        Ok(())
    );
    thread::sleep(QUIET);
    assert_eq!(host.wakes.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn input_door_checks_kind_and_exact_length_before_posting() {
    let mut host = host(HELLO, 9);
    host.wakes.recv_timeout(DEADLINE).unwrap();
    let shown = present(&mut host.session);
    let ack = settle(&mut host.session, shown, true);
    for invalid in [&[][..], &[0, 3], &[0, 1, 2, 3, 4, 5], &[1, 0], &[2]] {
        assert!(
            session_post_input(&mut host.session, invalid).is_err(),
            "{invalid:?}"
        );
    }
    let back = session_post_input(&mut host.session, &[1]).unwrap();
    assert_eq!(back, ack + 1);
}
