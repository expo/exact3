//! One arm for each row of the host's table (LLP 1189 §5.12 H3), and what
//! each makes of the runner's outcome (H4).
use super::{failed, Ended, Frame, Held, ModuleHost, Ready, Socket, Work};
use super::{CLOSE_REASON_BYTES, STAGED_BYTES};
use exact_js_vm_api::{Completion, HostArg, HostValue, RequestId, Shape, Value};
use exact_request_rule as rule;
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

fn text<'a>(args: &'a [HostArg], i: usize, what: &str) -> Result<&'a str, String> {
    match args.get(i) {
        Some(HostValue::String(s)) => Ok(s),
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

/// A list of name and value pairs, at most `count` of them and `bytes` of
/// names and values together, each checked before it is copied.
fn pairs(
    arg: Option<&HostArg>,
    count: usize,
    bytes: usize,
) -> Result<Vec<(String, String)>, String> {
    let Some(HostValue::Plan(Value::List(items), _)) = arg else {
        return Err("headers are a list of pairs".into());
    };
    if items.len() > count {
        let n = items.len();
        return Err(format!("a request's headers are {n}, over {count}"));
    }
    let (mut out, mut total) = (Vec::new(), 0);
    for pair in items.iter() {
        let Value::List(pair) = pair else {
            return Err("a header is a name and a value".into());
        };
        let [name, value] = &pair[..] else {
            return Err("a header is a name and a value".into());
        };
        let (Some(name), Some(value)) = (name.as_str(), value.as_str()) else {
            return Err("a header holds text".into());
        };
        total += name.len() + value.len();
        if total > bytes {
            return Err(format!("a request's headers are over {bytes} bytes"));
        }
        out.push((name.to_owned(), value.to_owned()));
    }
    Ok(out)
}

/// A close the server made, as the adapter's receive takes it: its code,
/// its reason and whether it closed cleanly.
fn closed(code: u16, reason: &str, clean: bool) -> Completion {
    let value = Value::record(vec![
        Value::Number(code.into()),
        Value::str(reason),
        Value::Bool(clean),
    ]);
    let shape = Shape::Record(vec![
        ("code".into(), Shape::Number),
        ("reason".into(), Shape::String),
        ("wasClean".into(), Shape::Bool),
    ]);
    Completion::Ok(HostValue::Plan(value, shape))
}

/// `text` pushed onto `line` as far as `max` bytes reach, cut at a
/// character boundary; whether all of it fit.
fn push_within(line: &mut String, text: &str, max: usize) -> bool {
    let room = max.saturating_sub(line.len());
    if text.len() <= room {
        line.push_str(text);
        return true;
    }
    let mut end = room;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    line.push_str(&text[..end]);
    false
}

impl ModuleHost {
    /// `ConsoleWrite`: the level and the formatted values, joined by spaces,
    /// into the source's logs. The marked line is built only as far as its
    /// bound, so no more of the values is copied.
    pub(super) fn console(&mut self, args: &[HostArg]) -> Result<HostValue, String> {
        let level = text(args, 0, "a console level")?;
        let method = Console::named(level).ok_or_else(|| format!("console has no {level}"))?;
        let Some(HostValue::Plan(Value::List(values), _)) = args.get(1) else {
            return Err("console writes a list of values".into());
        };
        let (mut line, max) = (method.mark(""), self.bounds.line);
        for (i, value) in values.iter().enumerate() {
            let value = value.as_str().ok_or("a console line holds text")?;
            if (i > 0 && !push_within(&mut line, " ", max)) || !push_within(&mut line, value, max) {
                break;
            }
        }
        self.logs.push_back(line);
        while self.logs.len() > self.bounds.lines {
            self.logs.pop_front();
        }
        Ok(HostValue::Undefined)
    }

    /// `Fetch`: the runner's request, held to the rule a declared source's
    /// is (its URL, method, headers and body), and admitted by the line of
    /// the app's grants a declared source's would be, which becomes its
    /// scope.
    pub(super) fn fetch(&mut self, request: RequestId, args: &[HostArg]) -> Result<(), String> {
        let method = text(args, 0, "a method")?;
        let url = text(args, 1, "a URL")?;
        rule::origin(url, &rule::FETCH)?;
        rule::method(method)?;
        let (count, bytes) = (self.bounds.headers, self.bounds.header_bytes);
        let headers = pairs(args.get(2), count, bytes)?;
        for (name, value) in &headers {
            rule::header(name)?;
            rule::value(name, value)?;
        }
        let body = match args.get(3) {
            Some(HostValue::String(s)) => s.as_str(),
            Some(HostValue::Null | HostValue::Undefined) | None => "",
            Some(other) => return Err(format!("a fetch's body is text, not {other:?}")),
        };
        if body.len() > MAX_HOST_WORK_BYTES {
            let (n, max) = (body.len(), MAX_HOST_WORK_BYTES);
            return Err(format!("a request body of {n} bytes is over {max} bytes"));
        }
        if !body.is_empty() {
            rule::body(method)?;
        }
        let line = exact_runner::grants::admitting(&self.grants, None, url)
            .ok_or(OUTSIDE_FETCH)?
            .to_owned();
        let mut out = Request::get(url);
        out.method = method.to_owned();
        out.headers = headers;
        out.body = body.as_bytes().to_vec();
        out.grants = Some(line);
        let token = self.hold(Held::Fetch(request))?;
        self.run(token, out);
        Ok(())
    }

    /// A fetch's outcome as its completion: a response whose body and
    /// headers are bounded, and its body UTF-8, before any of it is copied;
    /// or the executor's failure.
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
        let (count, max) = (response.headers.len(), self.bounds.headers);
        if count > max {
            let message = format!("a response's headers are {count}, over {max}");
            return failed(FailureKind::Refused, message);
        }
        let bytes: usize = (response.headers.iter())
            .map(|(name, value)| name.len() + value.len())
            .sum();
        if bytes > self.bounds.header_bytes {
            let max = self.bounds.header_bytes;
            let message = format!("a response's headers are {bytes} bytes, over {max} bytes");
            return failed(FailureKind::Refused, message);
        }
        let Ok(body) = String::from_utf8(response.body) else {
            let message = "a response body is not UTF-8".to_owned();
            return failed(FailureKind::Refused, message);
        };
        let headers = (response.headers.iter())
            .map(|(name, value)| Value::list(vec![Value::str(name), Value::str(value)]))
            .collect();
        let value = Value::record(vec![
            Value::Number(response.status.into()),
            Value::list(headers),
            Value::str(&body),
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
        })?;
        self.timers.insert(id, token);
        let out = Request::continuation(token).due(due.max(0) as u64);
        self.named.insert(token, id);
        self.run(token, out);
        Ok(())
    }

    /// `TimerCancel`: the continuation is cancelled and the timer answered
    /// `false`, also when its time has come and its completion waits.
    pub(super) fn cancel(&mut self, args: &[HostArg]) -> Result<HostValue, String> {
        let id = identity(args, "a timer")?;
        if let Some(token) = self.timers.remove(&id) {
            if let Some(Held::Timer { request, .. }) = self.held.get(&token).cloned() {
                self.stop(token, format!("timer {id} was cleared"));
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

    /// `SocketOpen`: a two-way socket stream, its URL held to the rule a
    /// declared source's is, admitted by its `net.websocket` line.
    pub(super) fn open(&mut self, request: RequestId, args: &[HostArg]) -> Result<(), String> {
        let id = identity(args, "a socket")?;
        let url = text(args, 1, "a URL")?;
        rule::origin(&url, &rule::SOCKET)?;
        if self.sockets.contains_key(&id) {
            return Err(format!("socket {id} is already open"));
        }
        let line = exact_runner::grants::admitting(&self.grants, None, &url)
            .ok_or(OUTSIDE_SOCKET)?
            .to_owned();
        let mut out = Request::socket(&url);
        out.grants = Some(line);
        let token = self.hold(Held::Socket(id))?;
        let socket = Socket {
            token,
            open: Some(request),
            close: None,
            receive: None,
            frames: VecDeque::new(),
            holding: 0,
            staged: 0,
        };
        self.sockets.insert(id, socket);
        self.named.insert(token, id);
        self.run(token, out);
        Ok(())
    }

    fn socket(&mut self, args: &[HostArg]) -> Result<(u64, &mut Socket), String> {
        let id = identity(args, "a socket")?;
        let socket = self.sockets.get_mut(&id);
        Ok((id, socket.ok_or_else(|| format!("no socket {id}"))?))
    }

    /// `SocketSend`: a text frame staged on the socket's stream, held to
    /// the runner's limits before it is copied; on a stream that has ended
    /// it is dropped, as a browser drops it.
    pub(super) fn send(&mut self, args: &[HostArg]) -> Result<HostValue, String> {
        let frame = text(args, 1, "a frame")?;
        let (n, max) = (frame.len(), self.bounds.frame);
        if n > max {
            return Err(format!("a frame of {n} bytes is over {max} bytes"));
        }
        let token = self.socket(args)?.1.token;
        if !self.held.contains_key(&token) {
            return Ok(HostValue::Undefined);
        }
        let socket = self.socket(args)?.1;
        if socket.staged + n > STAGED_BYTES {
            return Err("QuotaExceededError: socket buffer exceeds 1 MiB".into());
        }
        socket.staged += n;
        let op = SocketOp::Text(frame.to_owned());
        self.work.push(Work::Send { token, op });
        Ok(HostValue::Undefined)
    }

    /// `SocketClose`: the closing handshake staged on the stream, answered
    /// when the stream's close arrives.
    pub(super) fn close(&mut self, request: RequestId, args: &[HostArg]) -> Result<(), String> {
        let code = number(args, 1, "a close code")?;
        let reason = text(args, 2, "a close reason")?;
        let code = match code {
            NO_STATUS => 1000,
            1000. => 1000,
            n if (3000. ..=4999.).contains(&n) && n.fract() == 0. => n as u16,
            _ => return Err("InvalidAccessError: invalid socket close code".into()),
        };
        if reason.len() > CLOSE_REASON_BYTES {
            let why = "SyntaxError: socket close reason exceeds 123 UTF-8 bytes";
            return Err(why.into());
        }
        let reason = reason.to_owned();
        let (id, socket) = self.socket(args)?;
        if socket.close.is_some() {
            return Err(format!("socket {id} is already closing"));
        }
        let (token, opening) = (socket.token, socket.open.is_some());
        if !self.held.contains_key(&token) {
            self.complete(self.now, request, Completion::Ok(HostValue::Undefined));
            return Ok(());
        }
        self.socket(args)?.1.close = Some(request);
        if opening {
            // No close frame can be sent on a stream that has not opened:
            // it is stopped, and the open fails.
            self.stop(token, format!("socket {id} was closed before it opened"));
            self.ended(self.now, id, Ended::Stopped);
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
            Outcome::Closed {
                code,
                reason,
                was_clean,
            } => return self.ended(now, id, Ended::Closed(code, reason, was_clean)),
            Outcome::Failed { kind, message } => {
                return self.ended(now, id, Ended::Failed(kind, message))
            }
            other => {
                let message = format!("a socket was answered with {}", other.summary());
                return self.ended(now, id, Ended::Failed(FailureKind::Refused, message));
            }
        };
        let (max, queued) = (self.bounds.frame, self.bounds.queued);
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
                // What a module does not take fails its socket at the bound.
                None if socket.holding + n > queued => Some(format!(
                    "QuotaExceededError: frames waiting on socket {id} exceed {queued} bytes"
                )),
                None => None,
            };
            let Some(refusal) = refusal else {
                socket.holding += n;
                socket.frames.push_back((now, Frame::Text(message.data)));
                continue;
            };
            // Nothing more is taken from a stream whose frame was refused.
            let token = socket.token;
            socket
                .frames
                .push_back((now, Frame::Refused(refusal.clone())));
            self.stop(token, refusal);
            self.ended(now, id, Ended::Stopped);
            return;
        }
        self.pump(now, id);
    }

    /// Socket `id`'s stream ended at `now`, as `how` says. A local close
    /// waiting for it is answered: done, or the failure. A socket that
    /// never opened fails its open and is forgotten; one that did is
    /// forgotten once its receive has taken the end.
    fn ended(&mut self, now: i64, id: u64, how: Ended) {
        let Some(socket) = self.sockets.get_mut(&id) else {
            return;
        };
        let token = socket.token;
        let (open, close) = (socket.open.take(), socket.close.take());
        let opened = open.is_none();
        let mut done = Vec::new();
        match (open, close, how) {
            (Some(open), close, how) => {
                let failure = match how {
                    Ended::Failed(kind, message) => failed(kind, message),
                    _ => failed(
                        FailureKind::Refused,
                        format!("socket {id} closed before it opened"),
                    ),
                };
                done.push((open, failure));
                done.extend(close.map(|close| (close, Completion::Ok(HostValue::Undefined))));
            }
            (None, Some(close), Ended::Failed(kind, message)) => {
                done.push((close, failed(kind, message)));
            }
            (None, Some(close), _) => done.push((close, Completion::Ok(HostValue::Undefined))),
            (None, None, Ended::Failed(kind, message)) => {
                let why = format!("{kind:?}: {message}");
                socket.frames.push_back((now, Frame::Refused(why)));
            }
            (None, None, Ended::Closed(code, reason, clean)) => {
                let closed = Frame::Closed(code, reason, clean);
                socket.frames.push_back((now, closed));
            }
            (None, None, Ended::Stopped) => {}
        }
        socket.frames.push_back((now, Frame::End));
        self.settled(token);
        for (request, completion) in done {
            self.complete(now, request, completion);
        }
        if !opened {
            self.sockets.remove(&id);
            return;
        }
        self.pump(now, id);
    }

    /// Socket `id`'s receive, answered with its next frame when one waits,
    /// at the time the frame arrived, or at `now` if that is later.
    fn pump(&mut self, now: i64, id: u64) {
        let Some(socket) = self.sockets.get_mut(&id) else {
            return;
        };
        let Some(request) = socket.receive else {
            return;
        };
        // The end stays for every receive after it.
        let Some((at, frame)) = socket.frames.pop_front() else {
            return;
        };
        let (completion, held) = match frame {
            Frame::Text(frame) => {
                let n = frame.len();
                (Completion::Ok(HostValue::String(frame)), Some((id, n)))
            }
            Frame::Refused(why) => (failed(FailureKind::Refused, why), None),
            Frame::Closed(code, reason, clean) => (closed(code, &reason, clean), None),
            Frame::End => (Completion::Ok(HostValue::Null), None),
        };
        // A socket whose stream has ended is forgotten once its receive has
        // taken the end, or an error or a close after which the adapter
        // asks no more.
        let token = socket.token;
        if held.is_none() && !self.held.contains_key(&token) {
            self.sockets.remove(&id);
        }
        if let Some(socket) = self.sockets.get_mut(&id) {
            socket.receive = None;
        }
        self.taken += 1;
        let ready = Ready {
            request,
            completion,
            timer: None,
            frame: held,
        };
        self.ready.insert((now.max(at), self.taken), ready);
    }
}
