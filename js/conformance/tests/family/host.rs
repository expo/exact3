//! The scripted host of a family program: a virtual clock, and one host
//! event per script entry at its virtual time. A body stays here until the
//! program reads it; a read answers with every byte that has arrived.
//!
//! A script can also be hostile within the contract: `reply`, `answer`,
//! `want`, `opened` and `frame` complete a head, a read, a write, an open
//! and a receive with any value at all; `unsent` fails a write; and with
//! `late` set, the events due at the instant of a timer are queued behind
//! that timer's turn, so the program can cancel against a completion the
//! host holds queued.
use exact_js_vm_api::{platform::Operation, *};
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, VecDeque};

const FETCH: u32 = Operation::Fetch as u32;
const READ: u32 = Operation::FetchRead as u32;
const WRITE: u32 = Operation::FetchWrite as u32;
const CANCEL: u32 = Operation::FetchCancel as u32;
const SCHEDULE: u32 = Operation::TimerSchedule as u32;
const TIMER_CANCEL: u32 = Operation::TimerCancel as u32;
const OPEN: u32 = Operation::SocketOpen as u32;
const SEND: u32 = Operation::SocketSend as u32;
const CLOSE: u32 = Operation::SocketClose as u32;
const RECEIVE: u32 = Operation::SocketReceive as u32;

#[derive(Clone, Default, PartialEq)]
struct Transfer {
    head: Option<RequestId>,
    started: bool,
    arrived: Vec<u8>,
    ended: bool,
    failed: Option<String>,
    over: bool,
    cancelled: bool,
    read: Option<(RequestId, u32)>,
    write: Option<RequestId>,
    sent: bool,
    /// Answers a script holds for the reads to come, whatever they ask.
    forced: VecDeque<Json>,
    /// One of its requests was completed with a failure: the fetch is over.
    told: bool,
}

#[derive(Clone, PartialEq)]
enum Frame {
    Text(String),
    Binary(Vec<u8>),
    Close(f64, String),
    Raw(Json),
}

#[derive(Clone, Default, PartialEq)]
struct Socket {
    open: Option<RequestId>,
    opened: bool,
    close: Option<RequestId>,
    receive: Option<RequestId>,
    inbox: VecDeque<Frame>,
    over: bool,
}

#[derive(Clone, Default, PartialEq)]
pub struct Script {
    events: VecDeque<Json>,
    now: u64,
    order: u64,
    timers: BTreeMap<(u64, u64), (u64, RequestId)>,
    ready: VecDeque<(RequestId, Completion)>,
    fetches: BTreeMap<u64, Transfer>,
    sockets: BTreeMap<u64, Socket>,
    pub records: Vec<Json>,
    pub refusal: Option<String>,
    /// The fetch of each request posted and not yet delivered, and which
    /// of its requests it is.
    owner: BTreeMap<RequestId, (u64, &'static str)>,
    /// The requests whose queued completion a cancel replaced with null.
    pub replaced: Vec<&'static str>,
    /// Events due at a timer's instant are queued behind that timer's turn.
    pub late: bool,
    /// What `FetchCancel` answers in place of undefined.
    pub cancelled: Option<Json>,
    /// A seed: a cancel keeps the completion already queued for a request
    /// and adds its null, which the contract forbids.
    pub both: bool,
}

fn pairs() -> Shape {
    Shape::List(Box::new(Shape::List(Box::new(Shape::String))))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

/// A value a script writes as JSON, with the shape its own members give
/// it: `{"number": "NaN"}` is a number JSON cannot hold, and a list takes
/// the shape of its first item.
fn plan(json: &Json) -> (Value, Shape) {
    match json {
        Json::Null => (Value::Unit, Shape::Unit),
        Json::Bool(value) => (Value::Bool(*value), Shape::Bool),
        Json::Number(value) => (Value::Number(value.as_f64().unwrap()), Shape::Number),
        Json::String(text) => (Value::str(text), Shape::String),
        Json::Array(items) => {
            let (values, shapes): (Vec<_>, Vec<_>) = items.iter().map(plan).unzip();
            let item = shapes.into_iter().next().unwrap_or(Shape::Unit);
            (Value::list(values), Shape::List(Box::new(item)))
        }
        Json::Object(fields) if fields.len() == 1 && fields.contains_key("number") => {
            let number = fields["number"].as_str().unwrap().parse().unwrap();
            (Value::Number(number), Shape::Number)
        }
        Json::Object(fields) => {
            let (values, shapes): (Vec<_>, Vec<_>) = fields
                .iter()
                .map(|(name, value)| {
                    let (value, shape) = plan(value);
                    (value, (name.clone(), shape))
                })
                .unzip();
            (Value::record(values), Shape::Record(shapes))
        }
    }
}

/// A reply a script writes as JSON, as the host value it stands for:
/// `{"hex": ..}` is bytes, `{"undefined": true}` undefined, and any other
/// object or list a record or a list.
pub fn raw(json: &Json) -> HostValue {
    match json {
        Json::Null => HostValue::Null,
        Json::Bool(value) => HostValue::Bool(*value),
        Json::String(text) => HostValue::String(text.clone()),
        Json::Object(fields) if fields.len() == 1 && fields.contains_key("hex") => {
            HostValue::Bytes(unhex(fields["hex"].as_str().unwrap()).into())
        }
        Json::Object(fields) if fields.len() == 1 && fields.contains_key("undefined") => {
            HostValue::Undefined
        }
        Json::Array(_) | Json::Object(_) => match plan(json) {
            (Value::Number(number), _) => HostValue::Number(number),
            (value, shape) => HostValue::Plan(value, shape),
        },
        Json::Number(value) => HostValue::Number(value.as_f64().unwrap()),
    }
}

fn identity(args: &[HostArg]) -> u64 {
    match args.first() {
        Some(HostValue::Number(id)) => *id as u64,
        _ => u64::MAX,
    }
}

fn number(args: &[HostArg], at: usize) -> f64 {
    match args.get(at) {
        Some(HostValue::Number(n)) => *n,
        _ => f64::NAN,
    }
}

fn text(args: &[HostArg], at: usize) -> String {
    match args.get(at) {
        Some(HostValue::String(text)) => text.clone(),
        _ => String::new(),
    }
}

impl Script {
    pub fn new(script: &Json) -> Self {
        Self {
            events: script.as_array().unwrap().iter().cloned().collect(),
            ..Default::default()
        }
    }

    /// The next completion to deliver: an answer already owed, else
    /// whichever of the next script entry and the earliest timer is due
    /// first. A script entry nobody waits on changes the host and no turn.
    pub fn next(&mut self) -> Option<(RequestId, Completion)> {
        loop {
            if let Some(ready) = self.ready.pop_front() {
                self.owner.remove(&ready.0);
                return Some(ready);
            }
            let timer = self.timers.keys().next().copied();
            let at = self
                .events
                .front()
                .map(|event| event["at"].as_u64().unwrap());
            let event_first = match (at, timer) {
                (None, None) => return None,
                (Some(at), Some((due, _))) => at < due || (at == due && !self.late),
                (at, _) => at.is_some(),
            };
            if event_first {
                let event = self.events.pop_front().unwrap();
                self.now = self.now.max(at.unwrap());
                self.apply(&event);
            } else {
                let key = timer.unwrap();
                let (_, request) = self.timers.remove(&key).unwrap();
                self.now = key.0;
                // What the host receives at this instant it queues behind
                // the timer's turn: delivered after it, unless that turn
                // cancels what it answers.
                while self.late && self.events.front().is_some_and(|e| e["at"] == key.0) {
                    let event = self.events.pop_front().unwrap();
                    self.apply(&event);
                }
                self.ready
                    .push_front((request, Completion::Ok(HostValue::Bool(true))));
            }
        }
    }

    /// A fetch that is over, by a cancel or by a failure: each of its
    /// requests not yet delivered, but `kept`, is answered once, with
    /// null, in place of whatever was queued for it.
    fn hush(&mut self, id: u64, kept: Option<RequestId>) {
        let owner = &self.owner;
        let owed: Vec<(RequestId, &str)> = owner
            .iter()
            .filter(|(request, held)| held.0 == id && Some(**request) != kept)
            .map(|(request, held)| (*request, held.1))
            .collect();
        for (request, kind) in owed {
            let queued = |(held, _): &(RequestId, Completion)| *held == request;
            if self.ready.iter().any(queued) {
                self.replaced.push(kind);
                if !self.both {
                    self.ready.retain(|held| !queued(held));
                }
            }
            self.ready
                .push_back((request, Completion::Ok(HostValue::Null)));
        }
        if let Some(transfer) = self.fetches.get_mut(&id) {
            (transfer.head, transfer.read, transfer.write) = (None, None, None);
        }
    }

    fn refuse(&mut self, detail: String) {
        self.refusal.get_or_insert(detail);
    }

    fn apply(&mut self, event: &Json) {
        if let Some(id) = event["socket"].as_u64() {
            return self.socket_event(id, event);
        }
        let id = event["fetch"].as_u64().unwrap();
        let Some(transfer) = self.fetches.get_mut(&id) else {
            return;
        };
        if transfer.cancelled || transfer.over {
            return;
        }
        if let Some(reply) = event.get("reply") {
            transfer.started = true;
            if let Some(request) = transfer.head.take() {
                self.ready.push_back((request, Completion::Ok(raw(reply))));
            }
        } else if let Some(answer) = event.get("answer") {
            transfer.forced.push_back(answer.clone());
            self.pump(id);
        } else if let Some(message) = event["unsent"].as_str() {
            // A request body the host could not send: the fetch is over.
            if let Some(request) = transfer.write.take() {
                transfer.over = true;
                transfer.told = true;
                let failure = Completion::Err {
                    code: "Network".into(),
                    message: message.into(),
                };
                self.ready.push_back((request, failure));
                self.hush(id, Some(request));
            }
        } else if let Some(head) = event.get("head") {
            transfer.started = true;
            let headers = head["headers"].as_array().unwrap().iter().map(|pair| {
                Value::list(vec![
                    Value::str(pair[0].as_str().unwrap()),
                    Value::str(pair[1].as_str().unwrap()),
                ])
            });
            let reply = HostValue::Plan(
                Value::record(vec![
                    Value::Number(head["status"].as_f64().unwrap()),
                    Value::str(head["statusText"].as_str().unwrap_or_default()),
                    Value::list(headers.collect()),
                ]),
                Shape::Record(vec![
                    ("status".into(), Shape::Number),
                    ("statusText".into(), Shape::String),
                    ("headers".into(), pairs()),
                ]),
            );
            if let Some(request) = transfer.head.take() {
                self.ready.push_back((request, Completion::Ok(reply)));
            }
        } else if let Some(chunk) = event["chunk"].as_str().filter(|_| transfer.started) {
            transfer.arrived.extend(unhex(chunk));
            self.pump(id);
        } else if event["end"] == json!(true) && transfer.started {
            transfer.over = true;
            transfer.ended = true;
            self.pump(id);
        } else if let Some(message) = event["fail"].as_str() {
            transfer.over = true;
            if let Some(request) = transfer.head.take() {
                transfer.told = true;
                let failure = Completion::Err {
                    code: "Network".into(),
                    message: message.into(),
                };
                self.ready.push_back((request, failure));
                self.hush(id, Some(request));
            } else {
                // The read that is told of the failure ends the fetch for
                // its other requests: the one out now, or the next.
                transfer.failed = Some(message.into());
                transfer.arrived.clear();
                self.pump(id);
            }
        } else if event["want"] == json!(true) && !transfer.sent {
            if let Some(request) = transfer.write.take() {
                self.ready
                    .push_back((request, Completion::Ok(HostValue::Undefined)));
            }
        } else if let Some(garbage) = event.get("want") {
            if let Some(request) = transfer.write.take() {
                self.ready
                    .push_back((request, Completion::Ok(raw(garbage))));
            }
        }
    }

    /// Answers the read a transfer holds, if what it asks for is here.
    fn pump(&mut self, id: u64) {
        let transfer = self.fetches.get_mut(&id).unwrap();
        let Some((request, mode)) = transfer.read else {
            return;
        };
        let answer = if let Some(forced) = transfer.forced.pop_front() {
            Completion::Ok(raw(&forced))
        } else if let Some(message) = &transfer.failed {
            Completion::Err {
                code: "Network".into(),
                message: message.clone(),
            }
        } else if mode == 0 && !transfer.arrived.is_empty() {
            Completion::Ok(HostValue::Bytes(
                std::mem::take(&mut transfer.arrived).into(),
            ))
        } else if !transfer.ended {
            return;
        } else if mode == 0 {
            Completion::Ok(HostValue::Null)
        } else if mode == 1 {
            let bytes = std::mem::take(&mut transfer.arrived);
            let text = String::from_utf8_lossy(&bytes);
            Completion::Ok(HostValue::String(
                text.strip_prefix('\u{feff}').unwrap_or(&text).into(),
            ))
        } else {
            Completion::Ok(HostValue::Bytes(
                std::mem::take(&mut transfer.arrived).into(),
            ))
        };
        transfer.read = None;
        let failed = matches!(answer, Completion::Err { .. });
        transfer.told |= failed;
        self.ready.push_back((request, answer));
        if failed {
            self.hush(id, Some(request));
        }
    }

    fn socket_event(&mut self, id: u64, event: &Json) {
        let Some(socket) = self.sockets.get_mut(&id) else {
            return;
        };
        if socket.over {
            return;
        }
        if let Some(answer) = event.get("opened").filter(|_| !socket.opened) {
            socket.opened = true;
            if let Some(request) = socket.open.take() {
                self.ready.push_back((request, Completion::Ok(raw(answer))));
            }
        } else if let Some(frame) = event.get("frame").filter(|_| socket.opened) {
            socket.inbox.push_back(Frame::Raw(frame.clone()));
            self.receive(id);
        } else if event["open"] == json!(true) && !socket.opened {
            socket.opened = true;
            if let Some(request) = socket.open.take() {
                self.ready
                    .push_back((request, Completion::Ok(HostValue::Undefined)));
            }
        } else if let Some(message) = event["fail"].as_str().filter(|_| !socket.opened) {
            socket.over = true;
            if let Some(request) = socket.open.take() {
                let failure = Completion::Err {
                    code: "Network".into(),
                    message: message.into(),
                };
                self.ready.push_back((request, failure));
            }
        } else if !socket.opened {
        } else if let Some(text) = event["text"].as_str() {
            socket.inbox.push_back(Frame::Text(text.into()));
            self.receive(id);
        } else if let Some(binary) = event["binary"].as_str() {
            socket.inbox.push_back(Frame::Binary(unhex(binary)));
            self.receive(id);
        } else if let Some(close) = event["close"].as_array() {
            socket.over = true;
            if let Some(request) = socket.close.take() {
                // The echo of the program's own close.
                self.ready
                    .push_back((request, Completion::Ok(HostValue::Undefined)));
                if let Some(request) = socket.receive.take() {
                    self.ready
                        .push_back((request, Completion::Ok(HostValue::Null)));
                }
            } else {
                let code = close.first().and_then(Json::as_f64).unwrap_or(1005.0);
                let reason = close.get(1).and_then(Json::as_str).unwrap_or_default();
                socket.inbox.push_back(Frame::Close(code, reason.into()));
                self.receive(id);
            }
        }
    }

    fn receive(&mut self, id: u64) {
        let socket = self.sockets.get_mut(&id).unwrap();
        if socket.receive.is_none() || socket.inbox.is_empty() {
            return;
        }
        let request = socket.receive.take().unwrap();
        let value = match socket.inbox.pop_front().unwrap() {
            Frame::Text(text) => HostValue::String(text),
            Frame::Binary(bytes) => HostValue::Bytes(bytes.into()),
            Frame::Raw(frame) => raw(&frame),
            Frame::Close(code, reason) => HostValue::Plan(
                Value::record(vec![Value::Number(code), Value::str(&reason)]),
                Shape::Record(vec![
                    ("code".into(), Shape::Number),
                    ("reason".into(), Shape::String),
                ]),
            ),
        };
        self.ready.push_back((request, Completion::Ok(value)));
    }

    fn body(&mut self, value: Option<&HostArg>) -> Json {
        match value {
            Some(HostValue::Null) | Some(HostValue::Undefined) | None => Json::Null,
            Some(HostValue::String(text)) => json!(hex(text.as_bytes())),
            Some(HostValue::Bytes(bytes)) => json!(hex(bytes)),
            Some(HostValue::Bool(true)) => json!("stream"),
            other => {
                self.refuse(format!("unrecorded body {other:?}"));
                Json::Null
            }
        }
    }
}

impl Host for Script {
    fn post(&mut self, request: RequestId, op: u32, args: Vec<HostArg>) {
        let id = identity(&args);
        let kind = match op {
            FETCH => "head",
            READ => "read",
            WRITE => "write",
            _ => "",
        };
        // A request posted for a fetch that ended by a failure the program
        // has not been told of yet is completed with null, as its others.
        let owner = &self.owner;
        let untold = |(request, _): &(RequestId, Completion)| {
            owner.get(request).is_some_and(|held| held.0 == id)
        };
        if matches!(op, READ | WRITE)
            && self.fetches.get(&id).is_some_and(|transfer| transfer.told)
            && self.ready.iter().any(untold)
        {
            self.owner.insert(request, (id, kind));
            self.ready
                .push_back((request, Completion::Ok(HostValue::Null)));
            return;
        }
        if !kind.is_empty() {
            self.owner.insert(request, (id, kind));
        }
        match op {
            SCHEDULE => {
                let due = self.now + number(&args, 1) as u64;
                self.timers.insert((due, self.order), (id, request));
                self.order += 1;
            }
            FETCH => {
                let headers = match args.get(3) {
                    Some(HostValue::Plan(_, Shape::List(item))) if **item == Shape::Unit => {
                        json!([])
                    }
                    Some(HostValue::Plan(value, shape)) => {
                        exact_js_value::to_json(value, shape).unwrap_or(Json::Null)
                    }
                    _ => Json::Null,
                };
                let body = self.body(args.get(4));
                self.records
                    .push(json!({"op": "fetch", "fetch": id, "method": text(&args, 1),
                    "url": text(&args, 2), "headers": headers, "body": body}));
                let transfer = Transfer {
                    head: Some(request),
                    ..Default::default()
                };
                if self.fetches.insert(id, transfer).is_some() {
                    self.refuse(format!("fetch identity {id} used twice"));
                }
            }
            READ => {
                let mode = number(&args, 1) as u32;
                match self.fetches.get_mut(&id) {
                    Some(transfer)
                        if transfer.read.is_none() && !transfer.cancelled && !transfer.told =>
                    {
                        transfer.read = Some((request, mode));
                        self.pump(id);
                    }
                    _ => self.refuse(format!("read of fetch {id} the host cannot answer")),
                }
            }
            WRITE => {
                let Some(transfer) = self.fetches.get_mut(&id) else {
                    return self.refuse(format!("write to unknown fetch {id}"));
                };
                if transfer.cancelled || transfer.told {
                    return self.refuse(format!("write to fetch {id}, which is over"));
                }
                match args.get(1) {
                    Some(HostValue::Bytes(bytes)) => {
                        transfer.write = Some(request);
                        self.records
                            .push(json!({"op": "fetch.write", "fetch": id, "hex": hex(bytes)}));
                    }
                    _ => {
                        transfer.sent = true;
                        self.records
                            .push(json!({"op": "fetch.write", "fetch": id, "end": true}));
                        self.ready
                            .push_back((request, Completion::Ok(HostValue::Undefined)));
                    }
                }
            }
            OPEN => {
                self.records
                    .push(json!({"op": "socket.open", "socket": id, "url": text(&args, 1)}));
                let socket = Socket {
                    open: Some(request),
                    ..Default::default()
                };
                self.sockets.insert(id, socket);
            }
            CLOSE => {
                let Some(socket) = self.sockets.get_mut(&id) else {
                    return self.refuse(format!("close of unknown socket {id}"));
                };
                if !socket.opened && !socket.over {
                    // A close while connecting abandons the attempt.
                    socket.over = true;
                    self.records
                        .push(json!({"op": "socket.abandon", "socket": id}));
                    for request in socket.open.take().into_iter().chain([request]) {
                        self.ready
                            .push_back((request, Completion::Ok(HostValue::Null)));
                    }
                } else if socket.over {
                    self.ready
                        .push_back((request, Completion::Ok(HostValue::Undefined)));
                } else {
                    socket.close = Some(request);
                    self.records.push(json!({"op": "socket.close", "socket": id,
                        "code": number(&args, 1) as u64, "reason": text(&args, 2)}));
                }
            }
            RECEIVE => match self.sockets.get_mut(&id) {
                Some(socket) if socket.receive.is_none() => {
                    socket.receive = Some(request);
                    self.receive(id);
                }
                _ => self.refuse(format!("second receive on socket {id}")),
            },
            other => self.refuse(format!("unrecorded operation {other}")),
        }
    }

    fn call_sync(&mut self, op: u32, args: Vec<HostArg>) -> Result<HostValue, String> {
        let id = identity(&args);
        match op {
            TIMER_CANCEL => {
                let key = self.timers.iter().find(|(_, timer)| timer.0 == id);
                if let Some((&key, &(_, request))) = key {
                    self.timers.remove(&key);
                    self.ready
                        .push_back((request, Completion::Ok(HostValue::Bool(false))));
                }
            }
            SEND => {
                let frame = match args.get(1) {
                    Some(HostValue::String(text)) => {
                        json!({"op": "socket.send", "socket": id, "text": text})
                    }
                    Some(HostValue::Bytes(bytes)) => {
                        json!({"op": "socket.send", "socket": id, "hex": hex(bytes)})
                    }
                    other => return Err(format!("unrecorded frame {other:?}")),
                };
                self.records.push(frame);
            }
            CANCEL => {
                let Some(transfer) = self.fetches.get_mut(&id) else {
                    return Err(format!("cancel of unknown fetch {id}"));
                };
                let twice = std::mem::replace(&mut transfer.cancelled, true);
                // A transfer that ended here, and whose end the program was
                // told of, has only its body to drop.
                let owner = &self.owner;
                let untold = |(request, _): &(RequestId, Completion)| {
                    owner.get(request).is_some_and(|held| held.0 == id)
                };
                if !transfer.over || self.ready.iter().any(untold) {
                    self.records
                        .push(json!({"op": "fetch.cancel", "fetch": id}));
                }
                transfer.arrived.clear();
                transfer.forced.clear();
                let failed = transfer.failed.take();
                self.hush(id, None);
                if twice {
                    self.refuse(format!("fetch {id} cancelled twice"));
                }
                if let Some(failure) = failed {
                    return Ok(HostValue::String(failure));
                }
                if let Some(reply) = &self.cancelled {
                    return Ok(raw(reply));
                }
            }
            other => return Err(format!("unrecorded synchronous operation {other}")),
        }
        Ok(HostValue::Undefined)
    }
}
