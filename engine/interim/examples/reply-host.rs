use exact_engine_api::*;
use exact_engine_interim::{Interim, Links, DEFAULT_VIEWPORT};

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

fn main() {
    let path = std::env::args_os().nth(1).expect("supply a delivered plan");
    let plan = std::fs::read(path).unwrap();
    let mut links = Links::CORE;
    links.requests = Links::ALL.requests;
    let mut engine =
        Interim::from_plan_inputs::<false>(&plan, 7, Box::new(Fixed), DEFAULT_VIEWPORT, links)
            .unwrap();
    engine.open("/").unwrap();
    let first = engine.take_revision().unwrap().unwrap().header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            first.session,
            first.revision,
            first.generation
        )),
        Verdict::Accepted
    );
    let mut work = engine.take_work();
    assert_eq!(work.len(), 1);
    let capability = work.remove(0).capability;
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body: b"42".to_vec(),
    };
    assert_eq!(
        engine.deliver(&capability, reply.clone()),
        Verdict::Accepted
    );
    assert_eq!(engine.deliver(&capability, reply), Verdict::Consumed);
    let next = engine.take_revision().unwrap().unwrap().header;
    assert!(next.revision > first.revision);
}
