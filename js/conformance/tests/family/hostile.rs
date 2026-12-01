//! Hostile draws: programs over fetch and WebSocket whose host answers
//! with whatever the contract of each operation does not forbid, and with
//! what lies outside it where the contract says what the module then does
//! (`js/vm-api/src/platform.rs`). Every reply is a well-formed host value.
//! The law is not a recorded log: every promise a program holds settles,
//! and no turn fails.
//!
//! A program steps every ten virtual milliseconds. Host events fall on a
//! step's instant or five past it, so a reply and a program's own timer
//! can be due together; `late` then queues the reply behind the timer's
//! turn, where the program's abort, cancel or close meets it.
use serde_json::{json, Value as Json};

/// The generator the family's own drawer uses.
struct Draw(u32);

impl Draw {
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let a = self.0;
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.unit() * n as f64) as usize
    }
    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len())]
    }
    fn chance(&mut self, p: f64) -> bool {
        self.unit() < p
    }
    /// A step's instant, or five past it.
    fn instant(&mut self, steps: usize) -> u64 {
        10 * self.below(steps + 1) as u64 + 5 * self.below(2) as u64
    }
}

const PRELUDE: &str = r#"const out = [];
const log = (...parts) => { out.push(parts.join(" ")); };
const show = e => e !== null && typeof e === "object" && "message" in e ? e.constructor.name + ": " + e.message : String(e);
const sleep = ms => new Promise(done => setTimeout(done, ms));
const size = bytes => new Uint8Array(bytes).byteLength;
const open = new Set();
let made = 0;
const track = (label, promise) => { const name = label + ":" + made++; open.add(name); promise.then(() => { open.delete(name); log(name, "fulfilled"); }, e => { open.delete(name); log(name, "rejected", show(e)); }); return promise; };"#;

/// A status no response head may carry. A record cannot hold a number
/// that is not finite: the engine refuses one before any module reads it.
const STATUSES: &[&str] = &[
    "0", "99", "100", "101", "103", "199", "600", "999", "-1", "200.5", "1e21", r#""200""#, "null",
    "true",
];

/// Header lists: names that are no token, values that hold a line break,
/// a NUL or a code point past U+00FF, pairs of one and of three, items
/// that are not text, and lists that are no list.
const FAULTY_HEADERS: &[&str] = &[
    r#"[["a b","x"]]"#,
    r#"[["","x"]]"#,
    r#"[["é☃","x"]]"#,
    r#"[["x:y","1"]]"#,
    r#"[["na\nme","1"]]"#,
    r#"[["x-a","a\r\nb"]]"#,
    r#"[["x-a","nul\u0000x"]]"#,
    r#"[["x-a","☃"]]"#,
    r#"[["lonely"]]"#,
    r#"[["a","b","c"]]"#,
    r#"[[1,2]]"#,
    r#""text""#,
    "7",
];

/// Heads the contract allows and a module might still trip on.
const ALLOWED_HEADERS: &[&str] = &[
    "[]",
    r#"[["x-a","1"],["X-A","2"],["set-cookie","a=1"],["Set-Cookie","b=2"],["x-a","3"]]"#,
    r#"[["x-pad","  spaced \t"],["x-empty",""],["x-latin","éÿ"]]"#,
    "ENORMOUS",
];

/// A head completion that is no record of a head at all.
const NO_HEAD: &[&str] = &[
    r#""text""#,
    "7",
    "true",
    "null",
    r#"{"undefined":true}"#,
    r#"{"hex":"0102"}"#,
    "[]",
    "[1,2]",
    r#"{"status":200}"#,
    r#"{"headers":[]}"#,
];

/// What a read is completed with, whatever its mode asked for.
const ANSWERS: &[&str] = &[
    r#""text""#,
    "7",
    "true",
    "null",
    r#"{"undefined":true}"#,
    r#"{"hex":""}"#,
    r#"{"hex":"6869"}"#,
    r#"{"a":1}"#,
    "[1,2]",
];

/// What a write is completed with: its value means nothing.
const DEMANDS: &[&str] = &[
    "true",
    "7",
    r#""more""#,
    "null",
    "false",
    r#"{"hex":"00"}"#,
    r#"{"a":[1]}"#,
];

/// What a cancel answers: only text is a failure the transfer ended in.
const CANCELLED: &[&str] = &["7", r#"{"a":1}"#, "true", "null", r#""failed first""#];

/// What a receive is completed with beside a frame or a close. Null is not
/// among them: it retires an open socket and tells the program nothing, so
/// a host sends it only where nothing more of the session follows.
const FRAMES: &[&str] = &[
    "7",
    "true",
    r#"{"undefined":true}"#,
    r#"{"a":1}"#,
    r#"{"code":"x"}"#,
    "[1,2]",
    r#"{"hex":""}"#,
    r#""""#,
    r#"{"code":4000,"reason":"srv"}"#,
];

fn parse(text: &str) -> Json {
    serde_json::from_str(text).unwrap()
}

fn headers(r: &mut Draw, list: &[&str]) -> Json {
    match r.pick(list) {
        "ENORMOUS" => {
            let mut pairs: Vec<Json> = (0..300)
                .map(|i| json!([format!("x-{}", i % 150), "v".repeat(1 + i % 7)]))
                .collect();
            pairs.push(json!(["x-long", "L".repeat(32 << 10)]));
            Json::Array(pairs)
        }
        text => parse(text),
    }
}

fn head(r: &mut Draw) -> (&'static str, Json) {
    let status = *[200, 200, 201, 404, 599].get(r.below(5)).unwrap();
    match r.below(6) {
        0 => (
            "status",
            json!({"status": parse(r.pick(STATUSES)), "statusText": "", "headers": []}),
        ),
        1 | 2 => (
            "headers",
            json!({"status": status, "statusText": "OK", "headers": headers(r, FAULTY_HEADERS)}),
        ),
        3 => ("no head", parse(r.pick(NO_HEAD))),
        _ => (
            "allowed",
            json!({"status": status, "statusText": r.pick(&["", "OK", "odd \u{2603}\r\n"]), "headers": headers(r, ALLOWED_HEADERS)}),
        ),
    }
}

fn fetch(r: &mut Draw, index: usize) -> Json {
    let mut script = vec![];
    let upload = r.pick(&["none", "none", "none", "text", "bytes", "stream", "stream"]);
    let signal = r.pick(&[
        "none",
        "controller",
        "controller",
        "controller",
        "timeout",
        "any",
    ]);
    let consume = r.pick(&[
        "text", "text", "json", "buffer", "bytes", "reader", "reader", "loop", "clone", "cancel",
        "racing", "racing", "none",
    ]);
    let head_at = r.instant(2);
    let mut at = head_at;
    if upload == "stream" {
        for _ in 0..1 + r.below(4) {
            let when = r.instant(4);
            script.push(match r.below(5) {
                0 => json!({"at": when, "fetch": 1, "want": parse(r.pick(DEMANDS))}),
                1 => json!({"at": when, "fetch": 1, "unsent": "request body refused"}),
                _ => json!({"at": when, "fetch": 1, "want": true}),
            });
        }
    }
    let mut shape = "plain";
    match r.below(8) {
        0 => {
            shape = "failed";
            script.push(json!({"at": at, "fetch": 1, "fail": "connection refused"}));
        }
        1..=4 => {
            let (kind, reply) = head(r);
            shape = kind;
            script.push(json!({"at": at, "fetch": 1, "reply": reply}));
        }
        _ => script.push(json!({"at": at, "fetch": 1, "head":
            {"status": 200, "statusText": "OK", "headers": [["content-type", "text/plain"]]}})),
    }
    for _ in 0..r.below(4) {
        at += 5 * r.below(4) as u64;
        script.push(match r.below(4) {
            0 => json!({"at": at, "fetch": 1, "answer": parse(r.pick(ANSWERS))}),
            _ => json!({"at": at, "fetch": 1, "chunk": r.pick(&["6162", "7b7d", "c3a9", "00ff"])}),
        });
    }
    at += 5 * r.below(4) as u64;
    script.push(if r.chance(0.2) {
        json!({"at": at, "fetch": 1, "fail": "connection reset"})
    } else {
        json!({"at": at, "fetch": 1, "end": true})
    });
    script.sort_by_key(|event| event["at"].as_u64());
    let steps = (at / 10) as usize + 3;
    let mut lines = vec![
        "const c = new AbortController();".to_owned(),
        "let resp;".into(),
    ];
    let timeout = 10 * r.below(steps) as u64 + 5 * r.below(2) as u64;
    let signal = match signal {
        "controller" => "c.signal".to_owned(),
        "timeout" => format!("AbortSignal.timeout({timeout})"),
        "any" => format!("AbortSignal.any([c.signal, AbortSignal.timeout({timeout})])"),
        _ => String::new(),
    };
    let body = match upload {
        "text" => r#"method: "POST", body: "sent é""#,
        "bytes" => r#"method: "PUT", body: new Uint8Array([1, 2, 3])"#,
        "stream" => {
            lines.push("let sent = 0; const up = new ReadableStream({ pull(k) { if (sent < 3) k.enqueue(new Uint8Array([sent++])); else k.close(); } });".into());
            r#"method: "POST", body: up, duplex: "half""#
        }
        _ => "",
    };
    let init: Vec<String> = [body.to_owned(), signal.clone()]
        .into_iter()
        .enumerate()
        .filter(|(_, part)| !part.is_empty())
        .map(|(i, part)| {
            if i == 1 {
                format!("signal: {part}")
            } else {
                part
            }
        })
        .collect();
    lines.push(format!(
        r#"track("fetch", fetch("https://fixture.invalid/h?k={index}", {{{}}})).then(v => {{ resp = v; log("head", v.status, [...v.headers].length); }}, () => {{}});"#,
        init.join(", ")
    ));
    let controlled = signal.contains("c.");
    let stop = if controlled {
        "c.abort();"
    } else {
        r#"track("cancel", reader.cancel("enough"));"#
    };
    let taken = match consume {
        "text" => r#"track("text", resp.text());"#.to_owned(),
        "json" => r#"track("json", resp.json());"#.into(),
        "buffer" => r#"track("buffer", resp.arrayBuffer());"#.into(),
        "bytes" => r#"track("bytes", resp.bytes());"#.into(),
        "reader" => r#"{ const reader = resp.body.getReader(); const pump = () => track("read", reader.read()).then(step => step.done ? undefined : pump(), () => {}); pump(); }"#.into(),
        "loop" => r#"track("loop", (async () => { for await (const chunk of resp.body) log("piece", size(chunk)); })());"#.into(),
        "clone" => r#"{ const copy = resp.clone(); track("copy", copy.text()); track("text", resp.text()); }"#.into(),
        "cancel" => r#"{ const reader = resp.body.getReader(); track("first", reader.read()).then(() => track("cancel", reader.cancel("enough")), () => {}); }"#.into(),
        // A read and, in the same job, what abandons it.
        "racing" => format!(r#"{{ const reader = resp.body.getReader(); track("read", reader.read()); {stop} }}"#),
        _ => String::new(),
    };
    let consume_at = head_at as usize / 10 + 1 + r.below(3);
    // An abort falls on any step, and half the time on the instant of a
    // host event, where a late host holds that event's completion queued.
    let instants: Vec<usize> = script
        .iter()
        .map(|event| event["at"].as_u64().unwrap() as usize)
        .filter(|at| at % 10 == 0 && *at > 0)
        .map(|at| at / 10)
        .collect();
    let abort_at = if !instants.is_empty() && r.chance(0.5) {
        instants[r.below(instants.len())]
    } else {
        1 + r.below(steps)
    };
    for step in 1..=steps {
        lines.push("await sleep(10);".into());
        if step == abort_at && controlled && r.chance(0.8) {
            lines.push("c.abort();".into());
        }
        if step == consume_at && !taken.is_empty() {
            lines.push(format!("if (resp) {taken}"));
        }
    }
    lines.push("await sleep(10);".into());
    lines.push(r#"log("unsettled", [...open].join(","));"#.into());
    let mut program = json!({"name": format!("hostile-fetch-{index}"), "kind": super::HOSTILE, "shape": shape,
        "prelude": PRELUDE, "body": lines.join("\n"), "script": script, "late": r.chance(0.5)});
    if r.chance(0.3) {
        program["cancelled"] = parse(r.pick(CANCELLED));
    }
    program
}

fn socket(r: &mut Draw, index: usize) -> Json {
    let mut script = vec![];
    let mut at = r.instant(2);
    let mut shape = "plain";
    script.push(match r.below(6) {
        0 => json!({"at": at, "socket": 1, "fail": "connection refused"}),
        1 | 2 => {
            shape = "opened";
            json!({"at": at, "socket": 1, "opened": parse(r.pick(DEMANDS))})
        }
        _ => json!({"at": at, "socket": 1, "open": true}),
    });
    for _ in 0..r.below(5) {
        at += 5 * r.below(4) as u64;
        script.push(match r.below(4) {
            0 => {
                shape = "frame";
                json!({"at": at, "socket": 1, "frame": parse(r.pick(FRAMES))})
            }
            1 => json!({"at": at, "socket": 1, "binary": r.pick(&["", "0102"])}),
            _ => json!({"at": at, "socket": 1, "text": r.pick(&["", "one", "two"])}),
        });
    }
    // The server's close, or the echo of the program's own.
    at += 5 * r.below(4) as u64;
    script.push(json!({"at": at, "socket": 1, "close": [1000, ""]}));
    script.push(json!({"at": at + 5 * r.below(3) as u64, "socket": 1, "text": "after the close"}));
    let steps = (at / 10) as usize + 3;
    let inside = r.pick(&["", "", r#" ws.close(1000, "bye");"#, r#" ws.send("echo");"#]);
    let mut lines = vec![
        r#"const ws = new WebSocket("wss://fixture.invalid/s");"#.to_owned(),
        r#"ws.binaryType = "arraybuffer";"#.into(),
        r#"track("closed", new Promise(done => { ws.onclose = e => { log("close", e.code, e.wasClean, ws.readyState); done(); }; }));"#.into(),
        r#"ws.onopen = () => log("open", ws.readyState);"#.into(),
        r#"ws.onerror = e => log("error", ws.readyState);"#.into(),
        format!(r#"ws.onmessage = e => {{ log("message", typeof e.data);{inside} }};"#),
    ];
    if r.chance(0.5) {
        lines.push(r#"ws.addEventListener("message", e => log("heard", typeof e.data));"#.into());
    }
    let close_at = 1 + r.below(steps);
    let closes = r.chance(0.6);
    for step in 1..=steps {
        lines.push("await sleep(10);".into());
        if step == close_at && closes {
            lines.push(r#"ws.close(); log("closing", ws.readyState);"#.into());
        }
    }
    lines.push("await sleep(10);".into());
    lines.push(r#"log("unsettled", [...open].join(","));"#.into());
    script.sort_by_key(|event| event["at"].as_u64());
    json!({"name": format!("hostile-socket-{index}"), "kind": super::HOSTILE, "shape": shape,
        "prelude": PRELUDE, "body": lines.join("\n"), "script": script, "late": r.chance(0.5)})
}

/// A streamed request body against a host that demands the next chunk
/// with any value, cannot send one, or fails the head while a write is
/// out. With no head in the script, the first write is the one refused:
/// the fetch has then nothing else to settle it.
fn upload(r: &mut Draw, index: usize) -> Json {
    let mut script = vec![];
    let head = r.pick(&["plain", "plain", "failed", "none", "none"]);
    let mut at = 0;
    for i in 0..1 + r.below(4) {
        at += 5 * r.below(3) as u64;
        script.push(if (head == "none" && i == 0) || r.chance(0.25) {
            json!({"at": at, "fetch": 1, "unsent": "request body refused"})
        } else if r.chance(0.3) {
            json!({"at": at, "fetch": 1, "want": parse(r.pick(DEMANDS))})
        } else {
            json!({"at": at, "fetch": 1, "want": true})
        });
    }
    let head_at = r.instant(3);
    if head == "failed" {
        script.push(json!({"at": head_at, "fetch": 1, "fail": "connection refused"}));
    } else if head == "plain" {
        script.push(json!({"at": head_at, "fetch": 1, "head":
            {"status": 200, "statusText": "OK", "headers": []}}));
        script.push(json!({"at": head_at + 5 * r.below(3) as u64, "fetch": 1, "chunk": "6162"}));
        script.push(json!({"at": head_at + 10 + 5 * r.below(3) as u64, "fetch": 1, "end": true}));
    }
    script.sort_by_key(|event| event["at"].as_u64());
    let steps = (at.max(head_at) / 10) as usize + 4;
    let source = r.pick(&[
        "if (sent < 3) k.enqueue(new Uint8Array([sent++])); else k.close();",
        "if (sent < 3) k.enqueue(new Uint8Array([sent++])); else k.close();",
        r#"if (sent < 2) k.enqueue(new Uint8Array([sent++])); else k.error(new Error("source failed"));"#,
        r#"if (sent < 1) k.enqueue(new Uint8Array([sent++])); else k.enqueue("text");"#,
    ]);
    let mut lines = vec![
        "const c = new AbortController();".to_owned(),
        "let resp;".into(),
        format!(
            r#"let sent = 0; const up = new ReadableStream({{ pull(k) {{ {source} }}, cancel(reason) {{ log("source cancelled"); }} }});"#
        ),
        format!(
            r#"track("fetch", fetch("https://fixture.invalid/u?k={index}", {{method: "POST", body: up, duplex: "half", signal: c.signal}})).then(v => {{ resp = v; log("head", v.status); }}, () => {{}});"#
        ),
    ];
    let taken = r.pick(&[
        r#"track("text", resp.text());"#,
        r#"track("text", resp.text());"#,
        r#"{ const reader = resp.body.getReader(); const pump = () => track("read", reader.read()).then(step => step.done ? undefined : pump(), () => {}); pump(); }"#,
        "",
    ]);
    let consume_at = head_at as usize / 10 + 1 + r.below(3);
    let abort_at = if r.chance(0.3) { 1 + r.below(steps) } else { 0 };
    for step in 1..=steps {
        lines.push("await sleep(10);".into());
        if step == abort_at {
            lines.push("c.abort();".into());
        }
        if step == consume_at && !taken.is_empty() {
            lines.push(format!("if (resp) {taken}"));
        }
    }
    lines.push("await sleep(10);".into());
    lines.push(r#"log("unsettled", [...open].join(","));"#.into());
    json!({"name": format!("hostile-upload-{index}"), "kind": super::HOSTILE, "shape": format!("upload, head {head}"),
        "prelude": PRELUDE, "body": lines.join("\n"), "script": script, "late": r.chance(0.5)})
}

/// The hostile draws: 512 fetches, 128 sockets and 64 streamed request
/// bodies, from fixed seeds.
pub fn draw() -> Vec<Json> {
    let mut r = Draw(0x7189);
    let mut programs: Vec<Json> = (0..512).map(|index| fetch(&mut r, index)).collect();
    let mut r = Draw(0x8189);
    programs.extend((0..128).map(|index| socket(&mut r, index)));
    let mut r = Draw(0xa189);
    programs.extend((0..64).map(|index| upload(&mut r, index)));
    programs
}
