// The Notebook hosts' shared drive (`engine/interim/tests/linking/origin_styled.rs`): one
// set of links (a list without seek, as Notebook's registry selects), one port over the
// catalog the envelope declares, and one drive. Each product opens the list, adds a note
// typed into the draft, opens the added row and prints its title.
use exact_collection_api::origin::OriginInterim;
use exact_collection_door::{
    CollectionOp, CollectionReply, CollectionWork, Collections, OriginPort,
};
use exact_engine_api::*;
use exact_engine_interim::{Links, DEFAULT_VIEWPORT, LISTS_WITHOUT_SEEK};
use exact_engine_origin::{descriptor, Collecting, CollectionLinks, Origin};
use exact_plan::collection::Admission;

const APP: &str = "dev.exact.notebook";

fn links() -> Links {
    Links {
        router: None,
        requests: None,
        runner: exact_runner::RunnerLinks {
            lists: Some(&LISTS_WITHOUT_SEEK),
            ..exact_runner::RunnerLinks::CORE
        },
    }
}

/// The file argument `n` names, or nothing.
#[inline(never)]
fn input(n: usize) -> Vec<u8> {
    std::env::args_os()
        .nth(n)
        .map_or_else(Vec::new, |path| std::fs::read(path).unwrap_or_default())
}

fn origin() -> Origin {
    let mut next = 0u8;
    let draws = exact_runner::runner::Draws::Live(Box::new(move || {
        next = next.wrapping_add(1);
        [next; 16]
    }));
    Origin {
        app_id: APP.into(),
        epoch: 1,
        draws,
    }
}

fn present(engine: &mut Collecting) {
    while let Some(revision) = engine.take_revision().unwrap() {
        let h = revision.header;
        let ack = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
    }
}

/// Answer every released item until none is released.
fn serve(engine: &mut Collecting, port: &mut OriginInterim<'static>) {
    loop {
        let work = engine.take_collection_work();
        if work.is_empty() {
            return;
        }
        for CollectionWork { capability, op } in work {
            let reply = match op {
                CollectionOp::Open { app_id, name } => {
                    CollectionReply::Opened(port.open(&app_id, &name))
                }
                CollectionOp::Edit(edit) => CollectionReply::Edited(port.edit(edit)),
                CollectionOp::Read { from, limit } => {
                    CollectionReply::Read(port.read(&from, false, limit))
                }
                // An origin collection commits no page either.
                CollectionOp::Replace { .. } | CollectionOp::CommitPage(_) => {
                    panic!("an origin collection replaces nothing")
                }
            };
            let delivered = engine.deliver_collection(&capability, reply);
            assert_eq!(delivered, Verdict::Accepted);
            present(engine);
        }
    }
}

fn node(engine: &mut Collecting, test_id: &str) -> Node {
    let find = Question::Find {
        test_id: test_id.into(),
    };
    match engine.sync(find) {
        Ok(Answered::Node(Some(node))) => node,
        other => panic!("find {test_id}: {other:?}"),
    }
}

fn press(engine: &mut Collecting, test_id: &str) {
    let node = node(engine, test_id);
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    present(engine);
}

/// Open the list, add a note titled "a", open it and print the title it opened with.
fn drive(
    engine: Result<Collecting, String>,
    envelope: &[u8],
    collection: CollectionLinks,
) -> Collecting {
    let mut engine = engine.unwrap();
    let plan = collection.decode(envelope, Admission::Open).unwrap();
    let catalog = Box::leak(Box::new(descriptor(&plan, APP).unwrap()));
    let mut port =
        OriginInterim::admit_selected(catalog, APP, "notes", collection.interim_edit()).unwrap();
    engine.open("/").unwrap();
    present(&mut engine);
    serve(&mut engine, &mut port);
    let draft = node(&mut engine, "draft");
    let text = "a".into();
    let typed = engine.post(Event::Text { node: draft, text });
    assert_eq!(typed, Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    present(&mut engine);
    press(&mut engine, "add");
    serve(&mut engine, &mut port);
    press(&mut engine, "open-a");
    let title = node(&mut engine, "title");
    println!("{:?}", engine.sync(Question::Text { node: title }));
    engine
}
