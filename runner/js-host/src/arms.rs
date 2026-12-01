//! One arm for each row of the host's table (LLP 1189 §5.12 H3), and what
//! each makes of the runner's outcome (H4).
use super::{failed, Frame, Held, ModuleHost, Socket, Work};
use exact_js_vm_api::{Completion, HostArg, HostValue, RequestId, Shape, Value};
use exact_runner::{Console, FailureKind, Outcome, Request, SocketOp, MAX_HOST_WORK_BYTES};
use std::collections::VecDeque;

/// What the executor answers a fetch its grants do not admit; the host
/// answers the same before anything is sent.
const OUTSIDE_FETCH: &str = "outside the app's grants (net.fetch)";

/// And a socket.
const OUTSIDE_SOCKET: &str = "outside the app's grants (net.websocket)";

/// What a close without a code sends: a close frame's code must be 1000 or
/// 3000 to 4999 (`SocketOp::Close`), and the adapter reports 1005 itself.
const NO_STATUS: f64 = 1005.;

fn text(args: &[HostArg], i: usize, what: &str) -> Result<String, String> {
    match args.get(i) {
        Some(HostValue::String(s)) => Ok(s.clone()),
        other => Err(format!("{what} is text, not {other:?}")),
    }
}

fn number(args: &[HostArg], i: usize, what: &str) -> Result<f64, String> {
    match args.get(i) {
        Some(HostValue::Number(n)) => Ok(*n),
        other => Err(format!("{what} is a number, not {other:?}")),
    }
}

/// A host identity the adapter numbered: a whole number from 1.
fn identity(args: &[HostArg], what: &str) -> Result<u64, String> {
    let n = number(args, 0, what)?;
    (n >= 1. && n.fract() == 0. && n <= 9_007_199_254_740_991.)
        .then_some(n as u64)
        .ok_or_else(|| format!("{what} {n} is not an identity"))
}

/// A list of texts.
fn texts(value: &Value, what: &str) -> Result<Vec<String>, String> {
    let Value::List(items) = value else {
        return Err(format!("{what} is a list"));
    };
    (items.iter())
        .map(|item| (item.as_str().map(str::to_owned)).ok_or_else(|| format!("{what} holds text")))
        .collect()
}

/// A list of name and value pairs.
fn pairs(arg: Option<&HostArg>) -> Result<Vec<(String, String)>, String> {
    let Some(HostValue::Plan(Value::List(items), _)) = arg else {
        return Err("headers are a list of pairs".into());
    };
    (items.iter())
        .map(|pair| match &texts(pair, "a header")?[..] {
            [name, value] => Ok((name.clone(), value.clone())),
            _ => Err("a header is a name and a value".into()),
        })
        .collect()
}

/// Whether `url`'s scheme is one of `schemes`.
fn scheme(url: &str, schemes: &[&str]) -> bool {
    let named = url.split_once(':').map(|(s, _)| s.to_ascii_lowercase());
    named.is_some_and(|s| schemes.contains(&s.as_str()))
}

/// `line` cut to at most `max` bytes, at a character boundary.
fn cut(mut line: String, max: usize) -> String {
    if line.len() > max {
        let mut end = max;
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        line.truncate(end);
    }
    line
}

impl ModuleHost {
    /// `ConsoleWrite`: the level and the formatted values, joined by spaces,
    /// into the source's logs.
    pub(super) fn console(&mut self, args: &[HostArg]) -> Result<HostValue, String> {
        let level = text(args, 0, "a console level")?;
        let method = Console::named(&level).ok_or_else(|| format!("console has no {level}"))?;
        let Some(HostValue::Plan(values, _)) = args.get(1) else {
            return Err("console writes a list of values".into());
        };
        let line = cut(texts(values, "a console line")?.join(" "), self.bounds.line);
        self.logs.push_back(method.mark(&line));
        while self.logs.len() > self.bounds.lines {
            self.logs.pop_front();
        }
        Ok(HostValue::Undefined)
    }

    /// `Fetch`: the runner's request, admitted by the line of the app's
    /// grants a declared source's would be, which becomes its scope.
    pub(super) fn fetch(&mut self, request: RequestId, args: &[HostArg]) -> Result<(), String> {
        let method = text(args, 0, "a method")?;
        let url = text(args, 1, "a URL")?;
        let headers = pairs(args.get(2))?;
        let body = match args.get(3) {
            Some(HostValue::String(s)) => s.as_bytes().to_vec(),
            Some(HostValue::Null | HostValue::Undefined) | None => Vec::new(),
            Some(other) => return Err(format!("a fetch's body is text, not {other:?}")),
        };
        if !scheme(&url, &["http", "https"]) {
            return Err(format!("fetch reaches http and https, not {url}"));
        }
        if body.len() > MAX_HOST_WORK_BYTES {
            let (n, max) = (body.len(), MAX_HOST_WORK_BYTES);
            return Err(format!("a request body of {n} bytes is over {max} bytes"));
        }
        let line = exact_runner::grants::admitting(&self.grants, None, &url)
            .ok_or(OUTSIDE_FETCH)?
            .to_owned();
        for (name, value) in &headers {
            if [name, value].iter().any(|s| s.contains(['\r', '\n', '\0'])) {
                return Err(format!(
                    "fetch: the header `{name}` would have a line break"
                ));
            }
        }
        let mut out = Request::get(&url);
        out.method = method;
        out.headers = headers;
        out.body = body;
        out.grants = Some(line);
        let token = self.hold(Held::Fetch(request));
        out.fetch = Some(token);
        self.work.push(Work::Run {
            token,
            request: out,
        });
        Ok(())
    }

    /// A fetch's outcome as its completion: a response bounded before its
    /// body is copied, or the executor's failure.
    pub(super) fn reply(&self, outcome: Outcome) -> Completion {
        let response = match outcome {
            Outcome::Response(response) => response,
            Outcome::Failed { kind, message } => return failed(kind, message),
            other => {
                let message = format!("a fetch was answered with {}", other.summary());
                return failed(FailureKind::Refused, message);
            }
        };
        let (n, max) = (response.body.len(), self.bounds.body);
        if n > max {
            let message = format!("a response body of {n} bytes is over {max} bytes");
            return failed(FailureKind::Refused, message);
        }
        let headers = (response.headers.iter())
            .map(|(name, value)| Value::list(vec![Value::str(name), Value::str(value)]))
            .collect();
        let value = Value::record(vec![
            Value::Number(response.status.into()),
            Value::list(headers),
            Value::str(&String::from_utf8_lossy(&response.body)),
        ]);
        let pairs = Shape::List(Box::new(Shape::List(Box::new(Shape::String))));
        let shape = Shape::Record(vec![
            ("status".into(), Shape::Number),
            ("headers".into(), pairs),
            ("body".into(), Shape::String),
        ]);
        Completion::Ok(HostValue::Plan(value, shape))
    }

    /// `TimerSchedule`: a continuation the runner keeps back until its
    /// clock reaches the turn's time plus the delay (H1).
    pub(super) fn schedule(&mut self, request: RequestId, args: &[HostArg]) -> Result<(), String> {
        let id = identity(args, "a timer")?;
        let delay = number(args, 1, "a delay")?;
        let delay = if delay.is_finite() {
            delay.clamp(0., 1e15) as i64
        } else {
            0
        };
        if self.timers.contains_key(&id) {
            return Err(format!("timer {id} is already set"));
        }
        let due = self.now.saturating_add(delay);
        self.taken += 1;
        let order = self.taken;
        let token = self.hold(Held::Timer {
            id,
            request,
            due,
            order,
        });
        self.timers.insert(id, token);
        let mut out = Request::continuation(token).due(due.max(0) as u64);
        out.fetch = Some(token);
        self.work.push(Work::Run {
            token,
            request: out,
        });
        Ok(())
    }

    /// `TimerCancel`: the continuation is cancelled and the timer answered
    /// `false`, also when its time has come and its completion waits.
    pub(super) fn cancel(&mut self, args: &[HostArg]) -> Result<HostValue, String> {
        let id = identity(args, "a timer")?;
        if let Some(token) = self.timers.remove(&id) {
            if let Some(Held::Timer { request, .. }) = self.held.remove(&token) {
                self.work.push(Work::Cancel { token });
                self.complete(self.now, request, Completion::Ok(HostValue::Bool(false)));
            }
            return Ok(HostValue::Undefined);
        }
        let due = self
            .ready
            .values_mut()
            .find(|ready| ready.timer == Some(id));
        let ready = due.ok_or_else(|| format!("cancel of timer {id} the host does not hold"))?;
        ready.completion = Completion::Ok(HostValue::Bool(false));
        ready.timer = None;
        Ok(HostValue::Undefined)
    }

    /// `SocketOpen`: a two-way socket stream, admitted by its
    /// `net.websocket` line.
    pub(super) fn open(&mut self, request: RequestId, args: &[HostArg]) -> Result<(), String> {
        let id = identity(args, "a socket")?;
        let url = text(args, 1, "a URL")?;
        if !scheme(&url, &["ws", "wss"]) {
            return Err(format!("a socket reaches ws and wss, not {url}"));
        }
        if self.sockets.contains_key(&id) {
            return Err(format!("socket {id} is already open"));
        }
        let line = exact_runner::grants::admitting(&self.grants, None, &url)
            .ok_or(OUTSIDE_SOCKET)?
            .to_owned();
        let mut out = Request::socket(&url);
        out.grants = Some(line);
        let token = self.hold(Held::Socket(id));
        out.fetch = Some(token);
        let socket = Socket {
            token,
            open: Some(request),
            close: None,
            receive: None,
            frames: VecDeque::new(),
        };
        self.sockets.insert(id, socket);
        self.work.push(Work::Run {
            token,
            request: out,
        });
        Ok(())
    }

    fn socket(&mut self, args: &[HostArg]) -> Result<(u64, &mut Socket), String> {
        let id = identity(args, "a socket")?;
        let socket = self.sockets.get_mut(&id);
        Ok((id, socket.ok_or_else(|| format!("no socket {id}"))?))
    }

    /// `SocketSend`: a text frame staged on the socket's stream; on a
    /// stream that has ended it is dropped, as a browser drops it.
    pub(super) fn send(&mut self, args: &[HostArg]) -> Result<HostValue, String> {
        let frame = text(args, 1, "a frame")?;
        let (_, socket) = self.socket(args)?;
        let token = socket.token;
        if self.held.contains_key(&token) {
            let op = SocketOp::Text(frame);
            self.work.push(Work::Send { token, op });
        }
        Ok(HostValue::Undefined)
    }

    /// `SocketClose`: the closing handshake staged on the stream, answered
    /// when the stream's close arrives.
    pub(super) fn close(&mut self, request: RequestId, args: &[HostArg]) -> Result<(), String> {
        let code = number(args, 1, "a close code")?;
        let reason = text(args, 2, "a close reason")?;
        let code = if code == NO_STATUS { 1000 } else { code as u16 };
        let now = self.now;
        let (_, socket) = self.socket(args)?;
        let token = socket.token;
        socket.close = Some(request);
        if !self.held.contains_key(&token) {
            let (_, socket) = self.socket(args)?;
            socket.close = None;
            self.complete(now, request, Completion::Ok(HostValue::Undefined));
            return Ok(());
        }
        let op = SocketOp::Close { code, reason };
        self.work.push(Work::Send { token, op });
        Ok(())
    }

    /// `SocketReceive`: the next frame, or null once the stream has ended.
    pub(super) fn receive(&mut self, request: RequestId, args: &[HostArg]) -> Result<(), String> {
        let (id, socket) = self.socket(args)?;
        if socket.receive.is_some() {
            return Err(format!("socket {id} has a receive outstanding"));
        }
        socket.receive = Some(request);
        self.pump(self.now, id);
        Ok(())
    }

    /// What socket `id`'s stream brought at `now`.
    pub(super) fn streamed(&mut self, now: i64, id: u64, outcome: Outcome) {
        let messages = match outcome {
            Outcome::Message(message) => vec![message],
            Outcome::Messages(messages) => messages,
            Outcome::Closed { .. } => return self.ended(now, id, None),
            Outcome::Failed { kind, message } => return self.ended(now, id, Some((kind, message))),
            other => {
                let message = format!("a socket was answered with {}", other.summary());
                return self.ended(now, id, Some((FailureKind::Refused, message)));
            }
        };
        let max = self.bounds.frame;
        for message in messages {
            let Some(socket) = self.sockets.get_mut(&id) else {
                return;
            };
            if message.event == "open" {
                if let Some(request) = socket.open.take() {
                    self.complete(now, request, Completion::Ok(HostValue::Undefined));
                }
                continue;
            }
            let n = message.data.len();
            let refusal = match &message.binary {
                Some(_) => Some("a byte frame is not offered".to_owned()),
                None if n > max => Some(format!("a frame of {n} bytes is over {max} bytes")),
                None => None,
            };
            let Some(refusal) = refusal else {
                socket.frames.push_back(Frame::Text(message.data));
                continue;
            };
            // Nothing more is taken from a stream whose frame was refused.
            let token = socket.token;
            socket.frames.push_back(Frame::Refused(refusal));
            self.work.push(Work::Cancel { token });
            self.ended(now, id, None);
            return;
        }
        self.pump(now, id);
    }

    /// Socket `id`'s stream ended at `now`, with the executor's failure if
    /// it failed.
    fn ended(&mut self, now: i64, id: u64, failure: Option<(FailureKind, String)>) {
        let Some(socket) = self.sockets.get_mut(&id) else {
            return;
        };
        let token = socket.token;
        let open = socket.open.take();
        let close = socket.close.take();
        let mut done = Vec::new();
        match (open, failure) {
            (Some(open), Some((kind, message))) => done.push((open, failed(kind, message))),
            (Some(open), None) => {
                let message = format!("socket {id} closed before it opened");
                done.push((open, failed(FailureKind::Refused, message)));
            }
            (None, Some((kind, message))) => socket
                .frames
                .push_back(Frame::Refused(format!("{kind:?}: {message}"))),
            (None, None) => {}
        }
        socket.frames.push_back(Frame::End);
        done.extend(close.map(|close| (close, Completion::Ok(HostValue::Undefined))));
        self.held.remove(&token);
        for (request, completion) in done {
            self.complete(now, request, completion);
        }
        self.pump(now, id);
    }

    /// Socket `id`'s receive, answered with its next frame when one waits.
    fn pump(&mut self, now: i64, id: u64) {
        let Some(socket) = self.sockets.get_mut(&id) else {
            return;
        };
        let (Some(request), Some(frame)) = (socket.receive, socket.frames.front()) else {
            return;
        };
        let completion = match frame {
            Frame::Text(frame) => Completion::Ok(HostValue::String(frame.clone())),
            Frame::Refused(why) => failed(FailureKind::Refused, why.clone()),
            Frame::End => Completion::Ok(HostValue::Null),
        };
        if *frame != Frame::End {
            socket.frames.pop_front();
        }
        socket.receive = None;
        self.complete(now, request, completion);
    }
}
