//! The fixture host: every request the package sends is compared, field by
//! field, with the next line of the trace a reference engine recorded
//! (`js/conformance/trace.mjs`), and only an exact match releases the
//! recorded reply.
use exact_js_vm_api::{platform::Operation, *};
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, VecDeque};

pub const SILENCE: u32 = 1;
const FETCH: u32 = Operation::Fetch as u32;
const READ: u32 = Operation::FetchRead as u32;
const CONSOLE: u32 = Operation::ConsoleWrite as u32;
const SCHEDULE: u32 = Operation::TimerSchedule as u32;
const CANCEL: u32 = Operation::TimerCancel as u32;
const OPEN: u32 = Operation::SocketOpen as u32;
const SEND: u32 = Operation::SocketSend as u32;
const CLOSE: u32 = Operation::SocketClose as u32;
const RECEIVE: u32 = Operation::SocketReceive as u32;

/// The recorded trace of one fixture, by name.
pub fn recorded(name: &str) -> &'static str {
    macro_rules! traces {
        ($($name:literal),+) => {
            match name {
                $($name => include_str!(concat!("../../traces/", $name, ".jsonl")),)+
                _ => "",
            }
        };
    }
    traces!(
        "zod4",
        "zod3",
        "effect",
        "rpc",
        "rest",
        "realtime",
        "convex",
        "graphql",
        "protobuf",
        "dates",
        "markdown",
        "query",
        "count",
        "bell",
        "tide",
        "platform-fetch",
        "platform-console",
        "platform-url",
        "platform-utf8",
        "platform-timers",
        "platform-socket",
        "platform-socket-idle",
        "platform-timers-hostile"
    )
}

fn number(value: f64) -> Json {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

fn argument(value: &HostArg) -> Result<Json, String> {
    Ok(match value {
        HostValue::Undefined | HostValue::Null => Json::Null,
        HostValue::Bool(b) => json!(b),
        HostValue::Number(n) => number(*n),
        HostValue::String(s) => json!(s),
        HostValue::Plan(value, Shape::List(item)) if **item == Shape::Unit => {
            let _ = value;
            json!([])
        }
        HostValue::Plan(value, shape) => exact_js_value::to_json(value, shape)?,
        other => return Err(format!("unrecorded argument {other:?}")),
    })
}

/// The request as the trace states it, from the operation and its arguments.
fn request(op: u32, args: &[HostArg]) -> Result<Json, String> {
    let a = args.iter().map(argument).collect::<Result<Vec<_>, _>>()?;
    let field = |i: usize| a.get(i).cloned().unwrap_or(Json::Null);
    Ok(match op {
        SILENCE => json!({"op": "silence", "request": field(0)}),
        CONSOLE => {
            let text: Vec<_> = field(1)
                .as_array()
                .ok_or("console values")?
                .iter()
                .map(|v| v.as_str().unwrap_or_default().to_owned())
                .collect();
            json!({"op": "console", "level": field(0), "text": text.join(" ")})
        }
        // The trace states a fetch without the identity the program chose.
        FETCH => json!({"op": "fetch", "method": field(1), "url": field(2),
            "headers": field(3), "body": field(4)}),
        SCHEDULE => json!({"op": "timer.schedule", "id": field(0), "delay": field(1)}),
        CANCEL => json!({"op": "timer.cancel", "id": field(0)}),
        OPEN => json!({"op": "socket.open", "socket": field(0), "url": field(1)}),
        SEND => json!({"op": "socket.send", "socket": field(0), "text": field(1)}),
        CLOSE => json!({"op": "socket.close", "socket": field(0), "code": field(1),
            "reason": field(2)}),
        _ => json!({"op": op, "args": a}),
    })
}

fn pairs() -> Shape {
    Shape::List(Box::new(Shape::List(Box::new(Shape::String))))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Observation(pub Option<RequestId>, pub u32, pub Json);

/// A trace whose first line is `{"op":"clock"}` schedules timers on a
/// virtual clock instead of matching them: when no reply is queued, the
/// earliest held timer (by due time, then by order of scheduling) fires.
#[derive(Clone, Debug, Default, PartialEq)]
struct Clock {
    now: u64,
    order: u64,
    due: BTreeMap<(u64, u64), u64>,
}

#[derive(Clone)]
pub struct Trace {
    clock: Option<Clock>,
    expected: VecDeque<Json>,
    replies: VecDeque<(RequestId, Completion)>,
    observed: Vec<Observation>,
    refusal: Option<String>,
    held: BTreeMap<u64, RequestId>,
    receivers: BTreeMap<u64, RequestId>,
    mailbox: BTreeMap<u64, VecDeque<Option<String>>>,
    /// The recorded body of each fetch, held until the program reads it.
    bodies: BTreeMap<u64, Option<String>>,
}

impl Trace {
    pub fn new(text: &str) -> Self {
        let mut expected: VecDeque<Json> = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("trace line is JSON"))
            .collect();
        let clock = (expected.front() == Some(&json!({"op": "clock"}))).then(|| {
            expected.pop_front();
            Clock::default()
        });
        Self {
            clock,
            expected,
            replies: Default::default(),
            observed: vec![],
            refusal: None,
            held: BTreeMap::new(),
            receivers: BTreeMap::new(),
            mailbox: BTreeMap::new(),
            bodies: BTreeMap::new(),
        }
    }

    pub fn reply(&mut self) -> Option<(RequestId, Completion)> {
        if self.replies.is_empty() {
            let clock = self.clock.as_mut()?;
            let ((due, _), id) = clock.due.pop_first()?;
            clock.now = due;
            let request = self.held.remove(&id)?;
            return Some((request, Completion::Ok(HostValue::Bool(true))));
        }
        self.replies.pop_front()
    }
    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }
    pub fn operations(&self) -> impl Iterator<Item = u32> + '_ {
        self.observed.iter().map(|entry| entry.1)
    }

    /// Requests the realm still holds open: a timer the host has neither
    /// fired nor cancelled, or a socket receive with no message to deliver.
    pub fn outstanding(&self) -> Vec<RequestId> {
        if self.clock.is_some() {
            return self.receivers.values().copied().collect();
        }
        self.held
            .values()
            .chain(self.receivers.values())
            .copied()
            .collect()
    }

    pub fn same_records(&self, other: &Self) -> bool {
        self.observed == other.observed
            && self.clock == other.clock
            && self.held == other.held
            && self.receivers == other.receivers
            && self.mailbox == other.mailbox
            && self.bodies == other.bodies
            && self.expected == other.expected
            && self.replies == other.replies
    }

    pub fn finish(&self) -> Result<(), String> {
        if let Some(refusal) = &self.refusal {
            return Err(refusal.clone());
        }
        if let Some(next) = self.expected.front() {
            return Err(format!("unsent trace request {next}"));
        }
        if let Some((id, _)) = self.replies.front() {
            return Err(format!("undelivered trace reply {}", id.0));
        }
        if let Some((socket, _)) = self.mailbox.iter().find(|(_, queue)| !queue.is_empty()) {
            return Err(format!("undelivered message for socket {socket}"));
        }
        Ok(())
    }

    fn refuse(&mut self, detail: String) -> String {
        self.refusal.get_or_insert_with(|| detail.clone());
        detail
    }

    /// Compares the request with the next trace line and returns its reply.
    fn answer(
        &mut self,
        request_id: Option<RequestId>,
        op: u32,
        args: &[HostArg],
    ) -> Result<Json, String> {
        let actual = request(op, args).map_err(|e| self.refuse(e))?;
        if let Some(clock) = self
            .clock
            .as_mut()
            .filter(|_| op == SCHEDULE || op == CANCEL)
        {
            let id = socket_of(args);
            if op == SCHEDULE {
                let delay = actual["delay"].as_u64().unwrap_or(0);
                clock.due.insert((clock.now + delay, clock.order), id);
                clock.order += 1;
            } else {
                clock.due.retain(|_, timer| *timer != id);
            }
            self.observed.push(Observation(request_id, op, actual));
            return Ok(json!({"fire": false}));
        }
        let Some(mut next) = self.expected.front().cloned() else {
            return Err(self.refuse(format!("unrecorded request {actual}")));
        };
        let reply = next
            .as_object_mut()
            .and_then(|line| line.remove("reply"))
            .unwrap_or(Json::Null);
        if next != actual {
            return Err(self.refuse(format!("sent {actual}, recorded {next}")));
        }
        self.expected.pop_front();
        self.observed.push(Observation(request_id, op, actual));
        Ok(reply)
    }

    fn messages(&mut self, socket: u64, reply: &Json) {
        let queue = self.mailbox.entry(socket).or_default();
        for message in reply["messages"].as_array().into_iter().flatten() {
            queue.push_back(Some(message.as_str().unwrap_or_default().to_owned()));
        }
        self.pump(socket);
    }

    fn pump(&mut self, socket: u64) {
        let ready = self
            .mailbox
            .get(&socket)
            .is_some_and(|queue| !queue.is_empty());
        if ready {
            if let Some(request) = self.receivers.remove(&socket) {
                let message = self.mailbox.get_mut(&socket).unwrap().pop_front().unwrap();
                let value = message.map_or(HostValue::Null, HostValue::String);
                self.replies.push_back((request, Completion::Ok(value)));
            }
        }
    }
}

fn socket_of(args: &[HostArg]) -> u64 {
    match args.first() {
        Some(HostValue::Number(id)) => *id as u64,
        _ => u64::MAX,
    }
}

impl Host for Trace {
    fn post(&mut self, request: RequestId, op: u32, args: Vec<HostArg>) {
        if op == RECEIVE {
            let socket = socket_of(&args);
            let entry = json!({"op": "socket.receive", "socket": socket});
            self.observed.push(Observation(Some(request), op, entry));
            if self.receivers.insert(socket, request).is_some() {
                self.refuse(format!("second receive on socket {socket}"));
            }
            self.pump(socket);
            return;
        }
        if op == READ {
            let fetch = socket_of(&args);
            let mode = match args.get(1) {
                Some(HostValue::Number(mode)) => *mode as u32,
                _ => u32::MAX,
            };
            let entry = json!({"op": "fetch.read", "fetch": fetch, "mode": mode});
            self.observed.push(Observation(Some(request), op, entry));
            let value = match (self.bodies.get_mut(&fetch).map(Option::take), mode) {
                (None, _) => {
                    self.refuse(format!("read of fetch {fetch} the host does not hold"));
                    HostValue::Null
                }
                (Some(Some(body)), 1) => HostValue::String(body),
                (Some(Some(body)), 0 | 2) => HostValue::Bytes(body.into_bytes().into()),
                (Some(None), 0) => HostValue::Null,
                (Some(_), mode) => {
                    self.refuse(format!("second read of fetch {fetch}, mode {mode}"));
                    HostValue::Null
                }
            };
            self.replies.push_back((request, Completion::Ok(value)));
            return;
        }
        let completion = match self.answer(Some(request), op, &args) {
            Err(message) => Completion::Err {
                code: "FixtureHost".into(),
                message,
            },
            Ok(reply) => match op {
                SCHEDULE if reply["fire"] != json!(true) => {
                    let id = socket_of(&args);
                    assert!(self.held.insert(id, request).is_none());
                    return;
                }
                SCHEDULE => Completion::Ok(HostValue::Bool(true)),
                FETCH => {
                    let body = reply["body"].as_str().unwrap_or_default().to_owned();
                    self.bodies.insert(socket_of(&args), Some(body));
                    Completion::Ok(HostValue::Plan(
                        Value::record(vec![
                            Value::Number(reply["status"].as_f64().unwrap_or(0.0)),
                            Value::str(reply["statusText"].as_str().unwrap_or_default()),
                            Value::list(
                                reply["headers"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .map(|pair| {
                                        Value::list(vec![
                                            Value::str(pair[0].as_str().unwrap_or_default()),
                                            Value::str(pair[1].as_str().unwrap_or_default()),
                                        ])
                                    })
                                    .collect(),
                            ),
                        ]),
                        Shape::Record(vec![
                            ("status".into(), Shape::Number),
                            ("statusText".into(), Shape::String),
                            ("headers".into(), pairs()),
                        ]),
                    ))
                }
                OPEN => {
                    self.replies
                        .push_back((request, Completion::Ok(HostValue::Undefined)));
                    self.messages(socket_of(&args), &reply);
                    return;
                }
                CLOSE => {
                    let socket = socket_of(&args);
                    self.replies
                        .push_back((request, Completion::Ok(HostValue::Undefined)));
                    self.mailbox.entry(socket).or_default().push_back(None);
                    self.pump(socket);
                    return;
                }
                _ => Completion::Ok(match reply.get("value") {
                    Some(Json::String(text)) => HostValue::String(text.clone()),
                    _ => HostValue::Undefined,
                }),
            },
        };
        self.replies.push_back((request, completion));
    }

    fn call_sync(&mut self, op: u32, args: Vec<HostArg>) -> Result<HostValue, String> {
        let reply = self.answer(None, op, &args)?;
        match op {
            CANCEL => {
                let id = socket_of(&args);
                let Some(request) = self.held.remove(&id) else {
                    return Err(self.refuse(format!("cancel of timer {id} the host does not hold")));
                };
                self.replies
                    .push_back((request, Completion::Ok(HostValue::Bool(false))));
            }
            SEND => self.messages(socket_of(&args), &reply),
            _ => {}
        }
        Ok(HostValue::Undefined)
    }
}
