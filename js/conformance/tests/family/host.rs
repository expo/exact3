//! The scripted host of a family program: a virtual clock, and one host
//! event per script entry at its virtual time. A body stays here until the
//! program reads it; a read answers with every byte that has arrived.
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
    /// The head held for a module that posts the older four-argument fetch
    /// and takes the whole body in its one reply.
    whole: Option<Json>,
    older: bool,
}

#[derive(Clone, PartialEq)]
enum Frame {
    Text(String),
    Binary(Vec<u8>),
    Close(f64, String),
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
                return Some(ready);
            }
            let timer = self.timers.keys().next().copied();
            let at = self.events.front().map(|event| event["at"].as_u64().unwrap());
            let event_first = match (at, timer) {
                (None, None) => return None,
                (Some(at), Some((due, _))) => at <= due,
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
                return Some((request, Completion::Ok(HostValue::Bool(true))));
            }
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
        if transfer.older {
            if let Some(head) = event.get("head") {
                transfer.started = true;
                transfer.whole = Some(head.clone());
            } else if let Some(chunk) = event["chunk"].as_str().filter(|_| transfer.started) {
                transfer.arrived.extend(unhex(chunk));
            } else if let Some(request) = transfer.head.take() {
                transfer.over = true;
                let completion = match (event["fail"].as_str(), &transfer.whole) {
                    (None, Some(head)) => Completion::Ok(HostValue::Plan(
                        Value::record(vec![
                            Value::Number(head["status"].as_f64().unwrap()),
                            Value::list(vec![]),
                            Value::str(&String::from_utf8_lossy(&transfer.arrived)),
                        ]),
                        Shape::Record(vec![
                            ("status".into(), Shape::Number),
                            ("headers".into(), pairs()),
                            ("body".into(), Shape::String),
                        ]),
                    )),
                    (message, _) => Completion::Err {
                        code: "Network".into(),
                        message: message.unwrap_or("no head").into(),
                    },
                };
                self.ready.push_back((request, completion));
            }
            return;
        }
        if let Some(head) = event.get("head") {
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
                let failure = Completion::Err {
                    code: "Network".into(),
                    message: message.into(),
                };
                self.ready.push_back((request, failure));
            } else {
                transfer.failed = Some(message.into());
                transfer.arrived.clear();
                self.pump(id);
            }
        } else if event["want"] == json!(true) && !transfer.sent {
            if let Some(request) = transfer.write.take() {
                self.ready
                    .push_back((request, Completion::Ok(HostValue::Undefined)));
            }
        }
    }

    /// Answers the read a transfer holds, if what it asks for is here.
    fn pump(&mut self, id: u64) {
        let transfer = self.fetches.get_mut(&id).unwrap();
        let Some((request, mode)) = transfer.read else {
            return;
        };
        let answer = if let Some(message) = &transfer.failed {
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
        self.ready.push_back((request, answer));
    }

    fn socket_event(&mut self, id: u64, event: &Json) {
        let Some(socket) = self.sockets.get_mut(&id) else {
            return;
        };
        if socket.over {
            return;
        }
        if event["open"] == json!(true) && !socket.opened {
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
    fn post(&mut self, request: RequestId, op: u32, mut args: Vec<HostArg>) {
        let older = op == FETCH && args.len() == 4;
        if older {
            args.insert(0, HostValue::Number(self.fetches.len() as f64 + 1.0));
        }
        let id = identity(&args);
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
                self.records.push(json!({"op": "fetch", "fetch": id, "method": text(&args, 1),
                    "url": text(&args, 2), "headers": headers, "body": body}));
                let transfer = Transfer {
                    head: Some(request),
                    older,
                    ..Default::default()
                };
                if self.fetches.insert(id, transfer).is_some() {
                    self.refuse(format!("fetch identity {id} used twice"));
                }
            }
            READ => {
                let mode = number(&args, 1) as u32;
                match self.fetches.get_mut(&id) {
                    Some(transfer) if transfer.read.is_none() && !transfer.cancelled => {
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
                    self.records.push(json!({"op": "socket.abandon", "socket": id}));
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
                    Some(HostValue::String(text)) => json!({"op": "socket.send", "socket": id, "text": text}),
                    Some(HostValue::Bytes(bytes)) => json!({"op": "socket.send", "socket": id, "hex": hex(bytes)}),
                    other => return Err(format!("unrecorded frame {other:?}")),
                };
                self.records.push(frame);
            }
            CANCEL => {
                let Some(transfer) = self.fetches.get_mut(&id) else {
                    return Err(format!("cancel of unknown fetch {id}"));
                };
                let twice = std::mem::replace(&mut transfer.cancelled, true);
                // A transfer that ended here has only its body to drop.
                if !transfer.over {
                    self.records.push(json!({"op": "fetch.cancel", "fetch": id}));
                }
                transfer.arrived.clear();
                let owed = [
                    transfer.head.take(),
                    transfer.read.take().map(|read| read.0),
                    transfer.write.take(),
                ];
                for request in owed.into_iter().flatten() {
                    self.ready
                        .push_back((request, Completion::Ok(HostValue::Null)));
                }
                if twice {
                    self.refuse(format!("fetch {id} cancelled twice"));
                }
            }
            other => return Err(format!("unrecorded synchronous operation {other}")),
        }
        Ok(HostValue::Undefined)
    }
}
