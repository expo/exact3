//! A paged served collection: opened through `Collecting::new_selected` with the links
//! its build emitted, it asks two pages one at a time, commits each before asking the
//! next, and shows both pages' rows in the collection's order.
include!("served_host.rs");

use exact_collection_door::{CollectionOp, CollectionReply, PageAck, PageCommit};

/// The source's two pages: the first names the second by its cursor, the last none.
const PAGES: [&[u8]; 2] = [
    br#"{"items":[{"id":2,"title":"second"}],"next":"b"}"#,
    br#"{"items":[{"id":1,"title":"first"}],"next":null}"#,
];

/// Commit one page as the paged writer does: rows replace by key, at the next head.
fn commit(port: &mut ServedPort, page: PageCommit) -> CollectionReply {
    let collection = &port.catalog.collections[0];
    for row in page.rows {
        let key = collection.position(&row).unwrap().key;
        let held = (port.rows.iter()).position(|r| collection.position(r).unwrap().key == key);
        match held {
            Some(at) => port.rows[at] = row,
            None => port.rows.push(row),
        }
    }
    port.head += 1;
    CollectionReply::Paged(Box::new(Ok(PageAck {
        head: exact_collection_api::origin::OriginHead {
            seq: port.head,
            last_op: None,
        },
        load_id: 1,
        page: page.page,
        final_page: page.final_page,
    })))
}

/// Answer every collection item the engine releases until it releases none.
fn serve_pages(engine: &mut Collecting, port: &mut ServedPort) {
    loop {
        let work = engine.take_collection_work();
        if work.is_empty() {
            return;
        }
        for item in work {
            let reply = match item.op {
                CollectionOp::CommitPage(page) => commit(port, *page),
                op => port.answer(op),
            };
            let verdict = engine.deliver_collection(&item.capability, reply);
            assert_eq!(verdict, Verdict::Accepted);
            present(engine);
        }
    }
}

fn main() {
    let envelope = envelope();
    let mut engine = Collecting::new_selected(
        &envelope,
        7,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        links().into(),
        include!("paged_served.expr"),
        origin(),
    )
    .unwrap();
    let (plan, _) = CollectionPlan::decode_paged(&envelope, Admission::Open).unwrap();
    let mut port = ServedPort::new(&plan, APP);
    engine.open("/").unwrap();
    present(&mut engine);
    serve_pages(&mut engine, &mut port);
    for body in PAGES {
        let [work] = <[_; 1]>::try_from(engine.take_work()).expect("one page asked at a time");
        let reply = Reply::Response {
            status: 200,
            headers: vec![],
            body: body.to_vec(),
        };
        assert_eq!(engine.deliver(&work.capability, reply), Verdict::Accepted);
        present(&mut engine);
        serve_pages(&mut engine, &mut port);
    }
    assert!(engine.take_work().is_empty(), "the last page asks no next");
    assert_eq!(port.head, 2, "one commit a page");
    let runner = engine.runner().expect("open");
    let Some(exact_plan::Value::List(rows)) = runner.slot("items") else {
        panic!("the window's rows");
    };
    let titles: Vec<String> = (rows.iter())
        .map(|row| match row {
            exact_plan::Value::Record(fields) => fields[1].as_str().unwrap().to_owned(),
            other => panic!("a row: {other:?}"),
        })
        .collect();
    assert_eq!(titles, ["first", "second"]);
    println!("{titles:?}");
}
