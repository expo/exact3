use super::*;
use exact_engine_api::{Call, Write};
use exact_engine_interim::{Answering, Calling, Capability, Compiled, Declared, TicketHistory};
use exact_plan::{Plan, Value};
use exact_runner::{DataError, DataSource, Outcome, Request, RequestOut, Runner, Store};

#[derive(Default)]
struct Fetches(Option<PathBuf>);

impl DataSource for Fetches {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        unreachable!("the fixture answers with HTTP work")
    }

    fn answer(
        &mut self,
        _: &mut Store,
        source: &str,
        args: &[Value],
    ) -> Result<exact_runner::Answer, DataError> {
        let mut request = Request::get(&format!("https://example.test/{source}"));
        request.fetch = Some(match source {
            "first" => {
                self.0 = Some(PathBuf::from(args[0].as_str().unwrap()));
                1
            }
            "second" => 2,
            other => panic!("unexpected source {other}"),
        });
        Ok(exact_runner::Answer::Later(request))
    }

    fn take_aborted(&mut self) -> Vec<u64> {
        if self.0.as_ref().is_some_and(|signal| signal.is_file()) {
            self.0.take();
            vec![1]
        } else {
            Vec::new()
        }
    }

    fn parse(
        &mut self,
        _: &mut Store,
        _: &str,
        _: &[Value],
        reply: Outcome,
    ) -> Result<exact_runner::Answer, DataError> {
        match reply {
            Outcome::Response(response) => {
                Ok(Value::str(std::str::from_utf8(&response.body).unwrap()).into())
            }
            Outcome::Failed { message, .. } => Err(DataError::Unavailable(message)),
            other => panic!("unexpected outcome {other:?}"),
        }
    }
}

impl TicketHistory for Fetches {
    fn finished_ticket(&mut self, _: Ticket, _: Verdict) {}
    fn ticket_verdict(&self, _: Ticket) -> Option<Verdict> {
        None
    }
    #[cfg(exact_app_calls)]
    fn keep_finished_tickets(&self) -> bool {
        false
    }
    #[cfg(exact_app_calls)]
    fn visit_ticket(&self) {}
}

impl Answering for Fetches {
    const CALLS: bool = false;
    type Clock = <Declared as Answering>::Clock;
    fn fresh() -> Self {
        Self::default()
    }
    fn issued(&mut self, _: &RequestOut, _: &Capability) -> bool {
        false
    }
    fn released(&mut self) -> Vec<Call<Capability>> {
        Vec::new()
    }
    fn land(&mut self, _: &Plan, _: Ticket, reply: Reply) -> Result<Outcome, String> {
        exact_engine_interim::http(reply)
    }
    fn wrote(_: &mut Runner<Self>, _: Verdict, _: &mut Vec<Write>) {}
}

impl crate::SessionCalls for Fetches {}

#[test]
fn the_live_reply_is_journaled_after_its_aborted_sibling() {
    let dir = tempfile::tempdir().unwrap();
    let signal = dir.path().join("abort");
    let app = dir.path().join("app.contract");
    let source = format!(
        r#"component Notes
  resource a = first({:?}) as shape string else empty()
  resource b = second() as shape string else empty()
  view
    column
      text a
      text b
"#,
        signal.to_str().unwrap()
    );
    std::fs::write(&app, source).unwrap();
    let compiled = Compiled::new(dir.path()).unwrap();
    let engine = Calling::<Fetches>::compiled(&compiled, 7).unwrap();
    let mut state = State::new(engine, Box::new(|| unreachable!()), None, String::new());
    assert!(matches!(
        state.handle(Op::Open("/".into())).unwrap(),
        Answer::Opened(Ok(_))
    ));
    let Answer::Work(work) = state.handle(Op::TakeWork).unwrap() else {
        panic!("expected request work")
    };
    let [first, second]: [_; 2] = work.try_into().unwrap();
    assert_eq!((&*first.target, &*second.target), ("a", "b"));
    let (aborted, live) = (first.capability.ticket, second.capability.ticket);
    std::fs::write(&signal, "").unwrap();
    let from = state.journal.len();
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body: b"ready".to_vec(),
    };
    assert_eq!(
        state.answer(second.capability, reply.clone()),
        Verdict::Accepted
    );
    let [cancelled, answered] = &state.journal[from..] else {
        panic!("abort and live delivery")
    };
    assert!(
        matches!(cancelled, Entry::Deliver(ticket, None) if *ticket == aborted),
        "{cancelled:?}"
    );
    assert!(
        matches!(answered, Entry::Deliver(ticket, Some(answer)) if *ticket == live && answer == &reply),
        "{answered:?}"
    );
    assert!(!state.test_live(aborted));
    assert!(!state.test_live(live));
}
