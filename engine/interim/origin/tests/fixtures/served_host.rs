// The served-products hosts' shared drive: open the collection, take the source's reply,
// acknowledge its one replace, read the stored rows back and present them; the host prints
// the titles shown, in the collection's order. The store is the stand-in in
// `served_port.rs`, so a host missing what a flat reply needs to reach the screen fails.
use exact_collection_door::Collections;
use exact_engine_api::{Acknowledgement, Engine, Metrics, Platform, Question, Reply, Verdict};
use exact_engine_interim::{DEFAULT_VIEWPORT, LISTS_WITHOUT_SEEK};
use exact_engine_origin::{Collecting, Origin};
use exact_plan::collection::{Admission, CollectionPlan, Error};
use exact_runner::runner::{Draws, RequestLinks};
use exact_runner::RunnerLinks;

include!("served_port.rs");

const APP: &str = "dev.example.products";

struct Fixed;
impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

fn present(engine: &mut Collecting) {
    while let Some(revision) = engine.take_revision().unwrap() {
        let header = revision.header;
        let ack = Acknowledgement::new(header.session, header.revision, header.generation);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
    }
}

/// The product's envelope, from the first argument.
fn envelope() -> Vec<u8> {
    let path = std::env::args_os()
        .nth(1)
        .expect("pass the product's envelope");
    std::fs::read(path).unwrap()
}

fn links() -> RunnerLinks {
    RunnerLinks {
        requests: Some(&RequestLinks::LINKED),
        lists: Some(&LISTS_WITHOUT_SEEK),
        ..RunnerLinks::CORE
    }
}

fn origin() -> Origin {
    Origin {
        app_id: APP.into(),
        epoch: 1,
        draws: Draws::Live(Box::new(|| [7; 16])),
    }
}

/// Answer every collection item the engine releases until it releases none.
#[allow(dead_code)]
fn serve(engine: &mut Collecting, port: &mut ServedPort) {
    loop {
        let work = engine.take_collection_work();
        if work.is_empty() {
            return;
        }
        for item in work {
            let reply = port.answer(item.op);
            assert_eq!(
                engine.deliver_collection(&item.capability, reply),
                Verdict::Accepted
            );
            present(engine);
        }
    }
}

/// The source's reply: two rows in descending key order, the title and a mapped name apart.
#[allow(dead_code)]
const BODY: &[u8] =
    br#"[{"id":2,"title":"second","name":"two"},{"id":1,"title":"first","name":"one"}]"#;

/// Drive `engine` over `envelope`, read by `read` for the store, with the source's reply
/// `body`, and print the titles it
/// shows (each row's field `title` by place): they must be `shown`'s, in its order, and the
/// node of each row's test id presented.
#[allow(dead_code)]
fn run(
    engine: Result<Collecting, String>,
    envelope: &[u8],
    read: fn(&[u8], Admission) -> Result<CollectionPlan, Error>,
    body: &[u8],
    title: usize,
    shown: &[(&str, &str)],
) {
    let mut engine = engine.unwrap();
    let mut port = ServedPort::new(&read(envelope, Admission::Open).unwrap(), APP);
    engine.open("/").unwrap();
    present(&mut engine);
    serve(&mut engine, &mut port);
    let [work] = <[_; 1]>::try_from(engine.take_work()).expect("one source request");
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body: body.to_vec(),
    };
    assert_eq!(engine.deliver(&work.capability, reply), Verdict::Accepted);
    present(&mut engine);
    serve(&mut engine, &mut port);
    assert_eq!(port.head, 1, "one replace");
    let runner = engine.runner().expect("open");
    let Some(exact_plan::Value::List(rows)) = runner.slot("items") else {
        panic!("the window's rows");
    };
    let titles: Vec<String> = (rows.iter())
        .map(|row| match row {
            exact_plan::Value::Record(fields) => fields[title].as_str().unwrap().to_owned(),
            other => panic!("a row: {other:?}"),
        })
        .collect();
    assert_eq!(
        titles,
        shown.iter().map(|(_, title)| *title).collect::<Vec<_>>()
    );
    for (test_id, _) in shown {
        let find = Question::Find {
            test_id: test_id.to_string(),
        };
        let found = engine.sync(find);
        assert!(
            matches!(found, Ok(exact_engine_api::Answered::Node(Some(_)))),
            "{test_id} is presented: {found:?}"
        );
    }
    println!("{titles:?}");
}
