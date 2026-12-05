//! The order the thread hands waiting units to the writer.

use crate::served_outcome_tests::open_as;
use crate::served_settles_tests::rows;
use crate::served_tests::PRODUCTS;
use crate::session_tests::BOUND;
use crate::tests::*;
use crate::worker::{Report, Start, Worker};
use crate::*;
use exact_collection_door::{CollectionOp, CollectionReply, CollectionWork};
use exact_plan::collection::{Admission, CollectionPlan};

/// A served collection's replace that waits in the inbox with its open, posted before it,
/// is handed over behind the open, so the writer admits it on that open's answer. Handed
/// over in posting order it would be answered as posted to a collection never opened, after
/// the open succeeded.
#[test]
fn a_replace_posted_before_its_open_waits_behind_it() {
    let (dir, (_root, path)) = (<Dir>::default(), directory());
    let opened = CollectionPlan::decode(&envelope(PRODUCTS), Admission::Open).unwrap();
    let app_id = "dev.exact.products";
    let start = Start {
        origin_links: None,
        directory: dir.fresh(),
        path: path.clone(),
        schema: exact_core_origin::descriptor(&opened, app_id).unwrap(),
        app_id: app_id.into(),
        name: "items".into(),
    };
    let (send, reports) = std::sync::mpsc::channel();
    let send = std::sync::Mutex::new(send);
    let reply = move |report| drop(send.lock().unwrap().send(report));
    let worker: Worker<u32> = Worker::start(start, reply, || {}).unwrap();
    let next = || reports.recv_timeout(BOUND).expect("a report");
    assert!(matches!(next(), Report::Launched(Ok(_))));
    assert!(worker.parked_after(0), "the thread did not wait for a post");
    let work = |capability, op| Posted::Origin(CollectionWork { capability, op });
    let replace = CollectionOp::Replace { rows: rows(2) };
    worker.post_both(work(1, replace), work(2, open_as("items")));
    let answers = [next(), next()].map(|report| match report {
        Report::Answered(Answer::Origin { capability, reply }) => (capability, reply),
        other => panic!("an answer: {other:?}"),
    });
    assert!(
        matches!(
            &answers,
            [
                (2, CollectionReply::Opened(Ok(_))),
                (1, CollectionReply::Replaced(Ok(_)))
            ]
        ),
        "{answers:?}"
    );
}
