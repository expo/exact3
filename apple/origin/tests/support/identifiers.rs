use super::*;
use crate::{exact_apple_origin_start, OriginProduct, OriginRegistry};
use exact_apple_session::identifiers::exact_identifier_cursor_free;
use exact_engine_api::{Measurement, Metrics, Revision, StyledPlatform};
use exact_origin_start::Progress;
use std::{collections::BTreeMap, path::Path, ptr, slice, sync::mpsc, time::Duration};

#[no_mangle]
extern "C" fn exact_apple_origin_product_links() -> *mut c_void {
    let mut links = OriginRegistry::core();
    links.select_lists();
    links.linked.1 = exact_apple_session::accessibility::ACCESSIBLE_RECEIPTS;
    OriginProduct::new(links).into_raw()
}

struct Measure;

impl StyledPlatform for Measure {
    fn measure(&self, _: &Measurement<'_>) -> Metrics {
        Metrics {
            width: 40.,
            height: 22.,
            baseline: 17.,
        }
    }
}

extern "C" fn receive(context: *mut c_void, _: u32, node: u32, bytes: *const u8, count: usize) {
    let names = unsafe { &mut *context.cast::<BTreeMap<String, u32>>() };
    if !bytes.is_null() {
        let bytes = unsafe { slice::from_raw_parts(bytes, count) };
        if let Ok(name) = std::str::from_utf8(bytes) {
            names.insert(name.into(), node);
        }
    }
}

fn notebook(path: &Path) -> (*mut c_void, mpsc::Receiver<()>) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notebook/app.contract");
    let app = contract::compile_path_collection_mapped(&source).unwrap();
    let (wake, reports) = mpsc::channel();
    let signal = move || {
        let _ = wake.send(());
    };
    #[cfg(feature = "startup-probe")]
    let probe = std::sync::Arc::new(Probe::default());
    #[cfg(feature = "startup-probe")]
    let probe_wake: ProbeWake = std::sync::Arc::new(signal);
    #[cfg(feature = "startup-probe")]
    let signal = {
        let wake = probe_wake.clone();
        move || wake()
    };
    let mut starting = exact_apple_origin_start(
        app.envelope,
        path.join("Origin"),
        1,
        Box::new(Measure),
        Viewport {
            width: 402.,
            height: 750.,
            font: 17.,
        },
        Duration::from_secs(5),
        Box::new(signal),
        #[cfg(feature = "startup-probe")]
        probe.clone(),
    )
    .unwrap()
    .joining();
    let started = loop {
        match starting.pump() {
            Progress::Waiting(waiting) => starting = waiting,
            Progress::Ready(started) => break started,
            Progress::Refused(refused) => panic!("{refused}"),
        }
        reports.recv_timeout(Duration::from_secs(5)).unwrap();
    };
    let session = Presentation::new(
        started,
        #[cfg(feature = "startup-probe")]
        probe,
        #[cfg(feature = "startup-probe")]
        probe_wake,
    );
    (session, reports)
}

unsafe fn names(session: *mut c_void) -> BTreeMap<String, u32> {
    let mut names = BTreeMap::<String, u32>::new();
    let cursor = exact_origin_view_identifiers(
        session,
        ptr::null_mut(),
        ptr::from_mut(&mut names).cast(),
        receive,
    );
    exact_identifier_cursor_free(cursor);
    names
}

#[test]
fn the_certified_session_reads_identifiers_at_the_viewport_it_opens_with() {
    let directory = tempfile::tempdir().unwrap();
    let (session, _reports) = notebook(directory.path());
    let url = b"exact3:///";
    let identifiers;
    let revision = unsafe {
        assert!(exact_origin_view_resize(session, 322., 750., 17.));
        assert!(exact_origin_view_open(session, url.as_ptr(), url.len()));
        let revision = exact_origin_view_take(session).cast::<Revision>();
        assert!(!revision.is_null(), "open produced the first revision");
        identifiers = names(session);
        exact_origin_view_free(session);
        Box::from_raw(revision)
    };
    assert_eq!(revision.nodes.first().unwrap().width, 322.);
    let id = identifiers
        .get("notes")
        .expect("deliver the authored list identifier");
    assert!(
        revision.nodes.iter().any(|node| node.node == *id),
        "the identifier does not refer to the mounted list"
    );
}

#[cfg(feature = "startup-probe")]
#[test]
fn a_host_that_omits_post_released_leaves_the_edit_in_the_engine() {
    use exact_collection_door::CollectionOp;
    use exact_origin_start::Collection;

    let directory = tempfile::tempdir().unwrap();
    let (session, notifications) = notebook(directory.path());
    let url = b"exact3:///";
    unsafe {
        assert!(exact_origin_view_open(session, url.as_ptr(), url.len()));
        let button = loop {
            let raw = exact_origin_view_take(session).cast::<Revision>();
            if !raw.is_null() {
                let revision = Box::from_raw(raw);
                let h = &revision.header;
                let ids = names(session);
                assert!(exact_origin_view_acknowledge(
                    session,
                    &Acknowledgement::new(h.session, h.revision, h.generation),
                ));
                if let Some(node) = ids.get("add") {
                    let add = revision.nodes.iter().find(|n| n.node == *node).unwrap();
                    break Target::new(h.revision, add.node, add.generation);
                }
            }
            notifications.recv_timeout(Duration::from_secs(5)).unwrap();
            (*session.cast::<Presentation>()).pump();
        };
        while notifications.try_recv().is_ok() {}
        let posts = (*session.cast::<Presentation>()).probe_door().posts();
        assert!(exact_origin_view_press(session, &button));
        let host = &mut *session.cast::<Presentation>();
        // Execute the press turn and omit the host's post_released call.
        assert_eq!(Engine::run(&mut host.started.engine.0), Verdict::Accepted);
        assert_eq!(host.probe_engine().unsaved(), 1, "the edit stays pending");
        assert_eq!(host.probe_engine().head().unwrap().seq, 0);
        assert_eq!(
            host.probe_door().posts(),
            posts,
            "the writer receives no work from the press"
        );
        assert_eq!(
            notifications.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout),
            "the writer sends no outcome"
        );
        let released = host.started.engine.take_collection_work();
        assert!(
            matches!(released.as_slice(), [work] if matches!(work.op, CollectionOp::Edit(_))),
            "the edit is still in the engine's released work"
        );
        exact_origin_view_free(session);
    }
}
