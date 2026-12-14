//! The carrier's two ends over a real pipe. This test binary is the carrier: re-run with
//! `EXACT_CARRIER_PROBE` set, its test `carrier` serves a probe data source on standard
//! input and output, as a built carrier's `main` serves the app's; with it set to `glued`,
//! the seed: a serve loop that writes each answer straight after whatever the app printed.
use exact_data_seam::{DataError, DataSource, Value};
use exact_engine_api::{CallFailureKind, Reply};
use exact_engine_carrier::{serve, Adapter, Answered, Asked, Carrier, Heard, MARK};
use std::io::Write;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

struct Probe;
impl DataSource for Probe {
    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        match source {
            "echo" => Ok(Value::list(args.to_vec())),
            "error" => Err(DataError::Unavailable("no line today".into())),
            "panic" => panic!("the probe panics"),
            "abort" => std::process::abort(),
            "print" => {
                let mut out = std::io::stdout().lock();
                let _ = write!(out, "output the app did not end").and_then(|()| out.flush());
                Ok(Value::list(vec![]))
            }
            other => Err(DataError::UnknownSource(other.into())),
        }
    }
}

#[test]
fn carrier() {
    match std::env::var("EXACT_CARRIER_PROBE").as_deref() {
        Ok("glued") => glued(),
        Ok(_) => serve(Probe),
        Err(_) => return,
    }
    std::process::exit(0);
}

/// The seed's serve loop: an answer starts wherever the output stands.
fn glued() {
    use std::io::BufRead;
    let mut adapter = Adapter(Probe);
    for line in std::io::stdin().lock().lines() {
        let asked: Asked = serde_json::from_str(&line.unwrap()).unwrap();
        let reply = adapter.answer(&asked.source, &asked.args);
        let answered = serde_json::to_string(&Answered {
            key: asked.key,
            reply,
        })
        .unwrap();
        let mut out = std::io::stdout().lock();
        writeln!(out, "{MARK}{answered}")
            .and_then(|()| out.flush())
            .unwrap();
    }
}

fn started() -> (Carrier, mpsc::Receiver<Heard>) {
    started_as("serve")
}

fn started_as(probe: &str) -> (Carrier, mpsc::Receiver<Heard>) {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["carrier", "--exact", "--test-threads=1"]);
    command.env("EXACT_CARRIER_PROBE", probe);
    let (tell, heard) = mpsc::channel();
    let carrier = Carrier::start(command, move |h| drop(tell.send(h))).unwrap();
    (carrier, heard)
}

fn ask(carrier: &mut Carrier, key: u64, source: &str, args: Vec<Value>) {
    let args = Value::list(args).to_bytes();
    let asked = Asked {
        key,
        source: source.into(),
        args,
    };
    carrier.ask(&asked).unwrap();
}

fn next(heard: &mpsc::Receiver<Heard>) -> Heard {
    heard
        .recv_timeout(Duration::from_secs(30))
        .expect("the carrier answers")
}

fn failed(heard: Heard, key: u64) -> (CallFailureKind, String) {
    match heard {
        Heard::Answered(Answered {
            key: k,
            reply: Reply::Called(Err(f)),
        }) if k == key => (f.kind, f.message),
        other => panic!("{key}: {other:?}"),
    }
}

/// Five calls through the pipe: each answered in order, a failure and a panic named by
/// their source, and an answer after output the app did not end still heard.
fn answered_in_order(probe: &str) -> Result<(), String> {
    let (mut carrier, heard) = started_as(probe);
    ask(&mut carrier, 1, "echo", vec![Value::Number(3.)]);
    ask(&mut carrier, 2, "error", vec![]);
    ask(&mut carrier, 3, "panic", vec![]);
    ask(&mut carrier, 4, "print", vec![]);
    ask(&mut carrier, 5, "echo", vec![Value::str("after")]);
    let echoed = Value::list(vec![Value::Number(3.)]).to_bytes();
    let first = Answered {
        key: 1,
        reply: Reply::Called(Ok(echoed)),
    };
    // The first answer follows output the test harness did not end.
    let heard_first = next(&heard);
    if heard_first != Heard::Answered(first) {
        return Err(format!("the first answer: {heard_first:?}"));
    }
    let (kind, message) = failed(next(&heard), 2);
    assert_eq!(kind, CallFailureKind::Unavailable);
    assert!(
        message.starts_with("error: ") && message.contains("no line today"),
        "{message}"
    );
    let (kind, message) = failed(next(&heard), 3);
    assert_eq!(kind, CallFailureKind::Unavailable);
    assert!(
        message.starts_with("panic: the function panicked: the probe panics"),
        "{message}"
    );
    // What the app prints is not an answer; the carrier answers on after it and after a panic.
    let printed = Value::list(vec![]).to_bytes();
    let fourth = Heard::Answered(Answered {
        key: 4,
        reply: Reply::Called(Ok(printed)),
    });
    let heard_fourth = next(&heard);
    if heard_fourth != fourth {
        return Err(format!("after the app's output: {heard_fourth:?}"));
    }
    assert!(matches!(
        next(&heard),
        Heard::Answered(Answered { key: 5, .. })
    ));
    Ok(())
}

#[test]
fn each_call_is_answered_in_order_and_a_failure_names_its_source() {
    answered_in_order("serve").unwrap();
}

#[test]
fn seeded_an_answer_written_after_unended_output_is_not_heard() {
    let refused = answered_in_order("glued").unwrap_err();
    assert!(
        refused.starts_with("the first answer: Answered(Answered { key: 2"),
        "{refused}"
    );
}

#[test]
fn a_carrier_that_dies_is_heard_ending_once() {
    let (mut carrier, heard) = started();
    ask(&mut carrier, 1, "abort", vec![]);
    assert_eq!(next(&heard), Heard::Ended("its output closed".into()));
    let status = carrier.end();
    #[cfg(unix)]
    assert!(status.contains("signal"), "{status}");
    // Windows reports abort as a fast-fail exit.
    #[cfg(windows)]
    assert_eq!(status, "exit code: 0xc0000409");
    assert!(heard.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn a_command_that_does_not_start_is_refused() {
    let command = Command::new("/nonexistent/exact-carrier");
    let refused = Carrier::start(command, |_| {}).err().unwrap();
    assert!(
        refused.starts_with("the carrier did not start"),
        "{refused}"
    );
}
