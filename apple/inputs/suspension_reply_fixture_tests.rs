use exact_apple_session::links::Registry;
use exact_engine_api::*;
use exact_engine_interim::{Interim, Linked, WALK};
use exact_loader::{faults::Faults, Loaded};
use std::{ffi::c_void, slice};

pub fn request(image: bool) -> Vec<u8> {
    let image = if image {
        "      image \"picture.png\" width=20 height=20\n"
    } else {
        ""
    };
    contract::compile(&format!(
        r#"source read() as shape number
  url "https://fixture.example/value"
component App
  resource answer = read() as shape number
  view
    column
      text `${{answer}}` testId="answer"
{image}"#
    ))
    .unwrap()
    .encode()
}

pub struct Measure;
impl Platform for Measure {
    fn measure(&self, text: &str, size: f32, width: f32) -> Metrics {
        Metrics {
            width: (text.len() as f32 * size * 0.5).min(width),
            height: size,
            baseline: size,
        }
    }
}

pub unsafe extern "C" fn measure(
    bytes: *const u8,
    len: usize,
    size: f32,
    width: f32,
    out: *mut Metrics,
) {
    let text = std::str::from_utf8(slice::from_raw_parts(bytes, len)).unwrap();
    *out = Measure.measure(text, size, width);
}

pub fn links(plan: &[u8]) -> Linked {
    Linked(Interim::required_links(plan).unwrap(), WALK)
}

pub fn raw_links<S: exact_engine_interim::Answering>(plan: &[u8]) -> *mut c_void {
    let mut registry = Registry::<S>::new(links(plan));
    if registry.linked.0.requests.is_some() {
        registry.select_requests();
    }
    registry.into_raw()
}

fn reply() -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![],
        body: b"42".to_vec(),
    }
}

pub fn held_reply<E: SessionLifecycle>(engine: E, present: impl FnOnce(&mut E))
where
    E::Capability: Clone + std::fmt::Debug,
{
    let mut loaded = Loaded::new(engine, Faults::default(), exact_apple_session::BODY_CEILING);
    loaded.open("/").unwrap();
    present(&mut loaded.engine);
    let work = loaded.take_work();
    assert_eq!(work.len(), 1);
    let exchange = &work[0].capability;
    assert_eq!(
        loaded
            .engine
            .post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    let before = loaded.engine.turns(0);
    let refused = loaded.deliver(exchange, reply());
    assert_eq!(refused, Verdict::Suspended);
    assert!(!refused.delivered());
    assert_eq!(loaded.engine.turns(0), before);

    assert_eq!(
        loaded
            .engine
            .post_session_activity(SessionActivity::Running),
        Verdict::Accepted
    );
    // Poll from the original carrier. It must not need a second network reply.
    assert!(loaded.take_work().is_empty());
    let delivered = loaded.engine.turns(before.len() as u64);
    let committed = delivered
        .iter()
        .filter(|turn| {
            matches!(turn.cause, Cause::Deliver(ticket) if ticket == exchange.info().ticket)
                && turn.verdict == Verdict::Accepted
        })
        .count();
    let duplicate = loaded.deliver(exchange, reply());
    eprintln!("carrier: {refused:?}, {committed} committed after resume, duplicate {duplicate:?}");
    assert_eq!((committed, duplicate), (1, Verdict::Consumed));
}

pub type Poll = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    extern "C" fn(*mut c_void, *mut c_void),
    extern "C" fn(*mut c_void, u64),
);
pub type Deliver =
    unsafe extern "C" fn(*mut c_void, *const c_void, *mut c_void, *mut usize) -> *const u8;

pub unsafe fn foreign_reply(
    owner: *mut c_void,
    other: *mut c_void,
    poll: Poll,
    deliver: Deliver,
    response: unsafe extern "C" fn(u16) -> *mut c_void,
    body: unsafe extern "C" fn(*mut c_void, *const u8, usize),
    release: unsafe extern "C" fn(*mut c_void),
) {
    extern "C" fn start(context: *mut c_void, raw: *mut c_void) {
        unsafe { (&mut *context.cast::<Vec<*mut c_void>>()).push(raw) };
    }
    extern "C" fn abort(_: *mut c_void, _: u64) {}
    let mut work: Vec<*mut c_void> = Vec::new();
    poll(
        owner,
        (&mut work as *mut Vec<*mut c_void>).cast(),
        start,
        abort,
    );
    let [ticket] = <[_; 1]>::try_from(work).expect("one HTTP request");
    let send = |session| {
        let reply = response(200);
        body(reply, b"42".as_ptr(), 2);
        let mut len = 0;
        let verdict = deliver(session, ticket, reply, &mut len);
        std::str::from_utf8(slice::from_raw_parts(verdict, len))
            .unwrap()
            .to_owned()
    };
    let verdicts = [send(other), send(owner), send(owner)];
    release(ticket);
    assert_eq!(verdicts, ["WrongSession", "Accepted", "Consumed"]);
}
