use exact_core_engine::{CoreEngine, CoreLifecycle, HostInputs, Lifecycle};
use exact_engine_api::*;
use exact_loader::{faults::Faults, Loader};
use std::{cell::Cell, rc::Rc};

const REQUEST: &str = r#"source read() as shape number
  url "https://fixture.example/value"
component App
  resource answer = read() as shape number
  view
    text `${answer}`
"#;

struct Measure;

impl StyledPlatform for Measure {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let size = r.runs[0].style.font_size;
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

type Buffer = (usize, usize);

struct Receiver {
    engine: CoreEngine,
    received: Rc<Cell<Option<Buffer>>>,
    copy_reply: bool,
}

impl CoreLifecycle for Receiver {
    fn lifecycle_session(&self) -> u64 {
        self.engine.lifecycle_session()
    }
    fn lifecycle_posted_len(&self) -> usize {
        self.engine.lifecycle_posted_len()
    }
    fn lifecycle_clock_selected(&self) -> bool {
        self.engine.lifecycle_clock_selected()
    }
    fn lifecycle_queued_wake_owner(&self) -> Option<u64> {
        self.engine.lifecycle_queued_wake_owner()
    }
    fn lifecycle_turns_from_mut(&mut self, from: u64) -> &mut [Turn] {
        self.engine.lifecycle_turns_from_mut(from)
    }
}

impl Engine for Receiver {
    type Capability = <CoreEngine as Engine>::Capability;

    fn info(capability: &Self::Capability) -> CapabilityInfo {
        <CoreEngine as Engine>::info(capability)
    }
    fn post(&mut self, event: Event) -> Verdict {
        self.engine.post(event)
    }
    fn run(&mut self) -> Verdict {
        self.engine.run()
    }
    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.engine.sync(question)
    }
    fn deliver(&mut self, capability: &Self::Capability, reply: Reply) -> Verdict {
        let reply = if self.copy_reply {
            reply.clone()
        } else {
            reply
        };
        let Reply::Response { body, .. } = &reply else {
            panic!("expected the transport's response");
        };
        assert_eq!(self.received.replace(Some(buffer(body))), None);
        self.engine.deliver(capability, reply)
    }
    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        self.engine.take_work()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.engine.take_cancelled()
    }
    fn resize(&mut self, viewport: Viewport) -> Verdict {
        self.engine.resize(viewport)
    }
    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.acknowledge(shown)
    }
    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.refuse(shown)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        self.engine.take_revision()
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        self.engine.open(url)
    }
    fn url(&self) -> String {
        self.engine.url()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.engine.turns(from)
    }
}

fn buffer(body: &[u8]) -> Buffer {
    (body.as_ptr() as usize, body.len())
}

fn receiver(copy_reply: bool) -> (Receiver, Rc<Cell<Option<Buffer>>>) {
    let plan = contract::compile(REQUEST).unwrap();
    let engine = CoreEngine::new(
        plan,
        7,
        HostInputs {
            viewport: Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            platform: Box::new(Measure),
            column: exact_kernel_style::style::metrics::column(),
        },
    )
    .unwrap();
    let received = Rc::new(Cell::new(None));
    (
        Receiver {
            engine,
            received: received.clone(),
            copy_reply,
        },
        received,
    )
}

fn deliver<E: Engine>(mut engine: E, received: &Cell<Option<Buffer>>, bytes: usize) -> usize {
    engine.open("/").unwrap();
    let header = engine.take_revision().unwrap().unwrap().header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            header.session,
            header.revision,
            header.generation
        )),
        Verdict::Accepted
    );
    let mut loader = Loader::new(bytes);
    let mut transport = Faults::default();
    assert!(loader.pump(&mut engine, &mut transport, 0).is_empty());
    let [request] = transport
        .take_started()
        .try_into()
        .expect("one HTTP request");

    let mut body = vec![b' '; bytes];
    body[0] = b'7';
    let (sent, _) = buffer(&body);
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body,
    };
    assert_eq!(
        loader.complete(&request.capability, reply, 0),
        Verdict::Queued
    );
    let [(_, verdict)] = loader
        .pump(&mut engine, &mut transport, 0)
        .try_into()
        .expect("one delivery");
    assert_eq!(verdict, Verdict::Accepted);
    let (delivered, size) = received.get().expect("engine received the response");
    assert_eq!(size, bytes);
    assert_eq!(engine.take_revision().unwrap().unwrap().utf8, b"7");
    if delivered == sent {
        0
    } else {
        bytes
    }
}

fn check_delivery_allocation(copy_reply: bool) {
    let copied = [1024, 1024 * 1024].map(|bytes| {
        let (with, selected) = receiver(copy_reply);
        let (without, default) = receiver(copy_reply);
        let start = std::time::Instant::now();
        let copied = [
            deliver(Lifecycle::select(with), &selected, bytes),
            deliver(without, &default, bytes),
        ];
        println!(
            "{bytes} B response: {copied:?} B copied (Running, unselected), {:?}",
            start.elapsed()
        );
        copied
    });
    assert_eq!(
        copied,
        [[0, 0], [0, 0]],
        "the loader must move the transport's body allocation"
    );
}

#[test]
fn ordinary_delivery_moves_the_transport_buffer_at_both_sizes() {
    check_delivery_allocation(false);
}

#[test]
#[should_panic(expected = "the loader must move the transport's body allocation")]
fn seeded_body_copy_fails_the_delivery_allocation_check() {
    check_delivery_allocation(true);
}
