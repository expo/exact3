//! The paged writer's door: an open must name the launch's collection, a page and a read
//! wait for that open, a read starts at the low cut, and the durable worker carries a
//! whole load to the paged writer. Each check runs on the seeded writer too: the seed
//! answers an open of any names and takes a page before any open, and the check refuses it.
use super::*;
use crate::{
    tests::{Dir, Lite},
    worker::Start,
    Report, Worker,
};
use exact_collection_api::{Cut, Invalid};
use exact_collection_door::{OriginRefusal, PageRefused, ReplaceRefusal};
use std::{sync::mpsc, time::Duration};

fn open(app_id: &str, name: &str) -> CollectionOp {
    CollectionOp::Open {
        app_id: app_id.into(),
        name: name.into(),
    }
}

fn page(input: PageCommit) -> CollectionOp {
    CollectionOp::CommitPage(Box::new(input))
}

fn read(from: Cut) -> CollectionOp {
    CollectionOp::Read { from, limit: 8 }
}

/// The partition's catalog for a worker's launch, which owns it for the thread's life.
fn leaked() -> Descriptor<'static> {
    let collections: &'static [_] = Box::leak(Box::new([collection(KEY_ORDER)]));
    let ids: &'static [_] = Box::leak(Box::new([collections[0].id]));
    Descriptor {
        sources: Box::leak(Box::new([Source {
            id: SOURCE,
            collections: ids,
        }])),
        collections,
    }
}

/// Post the door's operations to a fresh paged writer; `seeded` drops the open's checks.
fn door(seeded: bool) -> Result<(), String> {
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[collection(KEY_ORDER).id],
        }],
        collections: &[collection(KEY_ORDER)],
    };
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    let mut writer = launch(&dir, &path, &schema);
    writer.unchecked_open = seeded;
    let writes = dir.counts().strict;
    let first = request(None, 1, false, rows(0..3, false));
    let not_opened = |reply: CollectionReply| match reply {
        CollectionReply::Paged(answer) => {
            *answer == Err(PageRefused::Replace(ReplaceRefusal::NotOpened))
        }
        _ => false,
    };
    if !not_opened(writer.answer(page(first.clone()))) {
        return Err("a page before an open was not refused as not opened".into());
    }
    if writer.answer(read(Cut::Low)) != CollectionReply::Read(Err(OriginRefusal::NotOpen)) {
        return Err("a read before an open was not refused as not open".into());
    }
    let wrong = [open("dev.exact.other", NAME), open(APP, "other")];
    for op in wrong {
        let refused = CollectionReply::Opened(Err(OriginRefusal::Descriptor));
        if writer.answer(op) != refused {
            return Err("an open naming another collection was not refused".into());
        }
        if !not_opened(writer.answer(page(first.clone()))) {
            return Err("a refused open admitted a page".into());
        }
    }
    if dir.counts().strict != writes {
        return Err("a refused page or open wrote to the store".into());
    }
    let CollectionReply::Opened(Ok(_)) = writer.answer(open(APP, NAME)) else {
        return Err("the launch's own open was refused".into());
    };
    let span = OriginRefusal::InvalidWindow(Invalid::Span);
    if writer.answer(read(Cut::High)) != CollectionReply::Read(Err(span)) {
        return Err("a read from a cut other than the low one was answered".into());
    }
    let CollectionReply::Paged(answer) = writer.answer(page(first)) else {
        return Err("a page was not answered as a page".into());
    };
    let ack = answer.map_err(|why| format!("the first page after the open: {why}"))?;
    assert_eq!((ack.load_id, ack.page, ack.final_page), (1, 1, false));
    Ok(())
}

#[test]
fn a_paged_door_checks_the_open_and_waits_for_it() {
    door(false).unwrap();
}

#[test]
fn the_door_check_refuses_a_writer_that_takes_a_page_before_its_open() {
    assert_eq!(
        door(true),
        Err("a page before an open was not refused as not opened".into())
    );
}

/// A two-page load through the durable worker: its open, both pages and a read, each
/// answered on the worker's thread by the paged writer.
#[test]
fn the_durable_worker_carries_a_paged_load_to_the_paged_writer() {
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    let start = |path: &Path| Start {
        directory: dir.fresh(),
        path: path.to_path_buf(),
        schema: leaked(),
        origin_links: None,
        app_id: APP.into(),
        name: NAME.into(),
    };
    let (send, reports) = mpsc::channel();
    let reply = move |report| send.send(report).map_err(|e| e.0);
    let worker = Worker::<u32>::start_paged(start(&path), reply, || {}).unwrap();
    let bound = Duration::from_secs(30);
    let next = || match reports.recv_timeout(bound).unwrap() {
        Report::Answered(Answer::Origin { capability, reply }) => (capability, reply),
        other => panic!("an answer, not {other:?}"),
    };
    assert!(matches!(
        reports.recv_timeout(bound),
        Ok(Report::Launched(Ok(_)))
    ));
    let post = |capability: u32, op| {
        let work = Posted::Origin(CollectionWork { capability, op });
        worker.post(work).unwrap()
    };
    post(1, open(APP, NAME));
    assert!(matches!(next(), (1, CollectionReply::Opened(Ok(_)))));
    post(2, page(request(None, 1, false, rows(0..3, false))));
    let (2, CollectionReply::Paged(first)) = next() else {
        panic!("page 1 was not answered as a page");
    };
    let first = (*first).unwrap();
    post(
        3,
        page(request(Some(first.load_id), 2, true, rows(3..6, false))),
    );
    let (3, CollectionReply::Paged(last)) = next() else {
        panic!("page 2 was not answered as a page");
    };
    assert_eq!(last.map(|ack| ack.final_page), Ok(true));
    post(4, read(Cut::Low));
    let (4, CollectionReply::Read(Ok(window))) = next() else {
        panic!("the read after the load was refused");
    };
    let shown: Vec<_> = window.rows.into_iter().map(|row| row.row).collect();
    assert_eq!(shown, rows(0..6, false));
    assert_eq!(worker.close(), Ok(0));
    // The flat start refuses a page by name, before its slot.
    let flat = Worker::<u32>::start(start(&path), |_| {}, || {}).unwrap();
    let work = Posted::Origin(CollectionWork {
        capability: 5,
        op: page(request(None, 1, true, Vec::new())),
    });
    let back = flat.post(work).map_err(|not| not.why);
    assert_eq!(back, Err(Refused::MigrationRequired));
}
