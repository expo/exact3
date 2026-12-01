//! The platform units against node's recorded traces, their named
//! refusals, and the fuel each charges per item of input.
use super::{run, trace, Fixture, Reading};
use exact_js_vm_api::{platform, BuiltinUnit};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
struct Cases {
    case: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    unit: String,
    answer: String,
    operation: String,
}

const SOURCE: &str = "export const available = true;";

fn unit(name: &str) -> BuiltinUnit {
    match name {
        "Fetch" => BuiltinUnit::Fetch,
        "Console" => BuiltinUnit::Console,
        "Url" => BuiltinUnit::Url,
        "TextEncoding" => BuiltinUnit::TextEncoding,
        "Timers" => BuiltinUnit::Timers,
        "WebSocket" => BuiltinUnit::WebSocket,
        other => panic!("unknown platform unit {other}"),
    }
}

fn fixture(name: &str, operation: &str, answer: &str, trace: String) -> Fixture {
    Fixture {
        name: name.into(),
        sha256: String::new(),
        operation: operation.into(),
        answer: answer.into(),
        trace,
        measure_only: false,
        seeded_unit: None,
    }
}

/// The unit's module with `anchor`, which must occur exactly once, replaced.
fn seeded(module: &'static str, anchor: &str, replacement: &str) -> (&'static str, String) {
    let unit = exact_js_platform::UNITS
        .iter()
        .find(|unit| unit.module == module)
        .unwrap();
    assert_eq!(
        unit.source.matches(anchor).count(),
        1,
        "{module}: seed anchor {anchor:?}"
    );
    (module, unit.source.replace(anchor, replacement))
}

/// Every case equals node's answer and sends exactly what node sent; every
/// host entry of every unit runs in some case.
pub fn recorded_cases() {
    let cases: Cases = toml::from_str(include_str!("../../platform.toml")).unwrap();
    let mut executed: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for case in &cases.case {
        let name = format!("platform-{}", case.name);
        let bit = unit(&case.unit) as u32;
        let row = run(
            &fixture(
                &name,
                &case.operation,
                &case.answer,
                trace::recorded(&name).into(),
            ),
            SOURCE,
        );
        assert_eq!(row.stage, "equal", "{name}: {}", row.stop);
        let selected = exact_js_platform::selected(bit)
            .fold(0, |mask, unit| mask | unit.bit as u32)
            & platform::UNITS;
        assert_eq!(
            row.units & platform::UNITS,
            selected,
            "{name}: platform units"
        );
        executed.entry(bit).or_default().extend(row.operations);
    }
    // A streamed request body and a cancelled fetch need the stream and
    // abort units, which these cases do not grant: the drawn family runs
    // those two entries (`fetch_family.rs`).
    let elsewhere = [
        platform::Operation::FetchWrite as u32,
        platform::Operation::FetchCancel as u32,
    ];
    for unit in exact_js_platform::UNITS {
        let wanted: BTreeSet<_> = unit
            .entries
            .iter()
            .map(|entry| entry.operation)
            .filter(|operation| !elsewhere.contains(operation))
            .collect();
        let seen = executed
            .get(&(unit.bit as u32))
            .cloned()
            .unwrap_or_default();
        assert_eq!(wanted, seen, "{:?}: executed host entries", unit.bit);
    }
}

/// Pin the bytes the default session draws from the crypto adapter on each target.
pub fn pinned_random_bytes() {
    let adapter = exact_js_platform::selected(BuiltinUnit::Crypto as u32)
        .next()
        .unwrap();
    let case = fixture(
        "crypto-bytes",
        "return Array.from(crypto.getRandomValues(new Uint8Array(16)))",
        "[160,241,61,144,83,134,189,40,160,141,237,26,139,119,13,199]",
        String::new(),
    );
    let row = run(&case, adapter.source);
    assert_eq!(row.stage, "equal", "{}", row.stop);
}

/// An option or input the platform does not offer is refused by name, with
/// no host call.
pub fn named_refusals() {
    for (name, operation, refusal) in [
        (
            "signal",
            r#"await fetch("https://fixture.invalid/", {signal: {aborted: true}});"#,
            "Expected signal to be an instance of AbortSignal",
        ),
        (
            "redirect",
            r#"await fetch("https://fixture.invalid/", {redirect: "error"});"#,
            "fetch does not offer redirect: error",
        ),
        (
            "manual",
            r#"await fetch("https://fixture.invalid/", {redirect: "manual"});"#,
            "fetch does not offer redirect: manual",
        ),
        (
            "credentials",
            r#"await fetch("https://fixture.invalid/", {credentials: "include"});"#,
            "fetch does not offer credentials: include",
        ),
        (
            "relative",
            r#"await fetch("/pull?tag=t1");"#,
            "a relative reference needs a base",
        ),
        (
            "cache",
            r#"await fetch("https://fixture.invalid/", {cache: "no-store"});"#,
            "fetch does not offer cache: no-store",
        ),
        (
            "duplex",
            r#"await fetch("https://fixture.invalid/", {method: "POST", body: "x", duplex: "full"});"#,
            "fetch does not offer duplex: full",
        ),
        (
            "blob",
            r#"await new Response("x").blob();"#,
            "Response.blob is not offered: read arrayBuffer() or bytes()",
        ),
        (
            "form",
            r#"await new Response("a=1").formData();"#,
            "Response.formData is not offered: read text() and parse it",
        ),
        (
            "stream",
            r#"(await fetch("https://fixture.invalid/")).body;"#,
            "A body stream needs exact:streams: grant BuiltinUnit::Streams",
        ),
        (
            "console",
            r#"console.log({a: 1});"#,
            "an object argument is not offered",
        ),
        (
            "format",
            r#"console.log("%s", "a");"#,
            "format directives are not offered",
        ),
        (
            "scheme",
            r#"new URL("mailto:a@b.invalid");"#,
            "URL offers the schemes",
        ),
        (
            "idna",
            r#"new URL("https://bücher.invalid/");"#,
            "Internationalized URL hosts",
        ),
        (
            "ipv6",
            r#"new URL("https://[::1]/");"#,
            "IPv6 URL hosts are not offered",
        ),
        (
            "decoder",
            r#"new TextDecoder("latin1");"#,
            "latin1 is not offered",
        ),
        (
            "streaming",
            r#"new TextDecoder().decode(new Uint8Array(1), {stream: true});"#,
            "streaming is not offered",
        ),
        (
            "string timer",
            r#"setTimeout("1", 1);"#,
            "code strings are not compiled",
        ),
        (
            "protocols",
            r#"new WebSocket("wss://fixture.invalid/", ["chat"]);"#,
            "subprotocols are not offered",
        ),
    ] {
        let trace = if name == "stream" {
            concat!(
                r#"{"op":"fetch","method":"GET","url":"https://fixture.invalid/","headers":[],"body":null,"#,
                r#""reply":{"status":200,"headers":[],"body":""}}"#,
                "\n"
            )
            .into()
        } else {
            String::new()
        };
        let row = run(&fixture(name, operation, "true", trace), SOURCE);
        assert!(row.stop.contains(refusal), "{name}: {}", row.stop);
        let calls = row.operations.len();
        assert!(
            calls == usize::from(name == "stream"),
            "{name}: {calls} host calls"
        );
    }
}

/// Fuel per item of input, the slope between 64 and 4,096 items, stays
/// inside `[low, high]`, and every reading is under `base + high * n`. Each
/// seed stops paying for part of the per-item work with the answer unchanged,
/// and the lower bound refuses it.
pub fn platform_work() {
    let work = |reading: &Reading| reading.fuel - reading.setup_fuel;
    let sizes = [64u64, 512, 1024, 4096];
    for (unit, operation, trace, base, low, high, seed) in cases() {
        let measure = |seeded_unit: Option<(&'static str, String)>| {
            sizes
                .iter()
                .map(|&n| {
                    let operation = operation.replace('N', &n.to_string());
                    let mut case = fixture(unit, &operation, "true", lines(trace, n));
                    case.measure_only = true;
                    case.seeded_unit = seeded_unit.clone();
                    let row = run(&case, SOURCE);
                    assert_eq!(row.stage, "equal", "{unit} at {n}: {}", row.stop);
                    work(&row)
                })
                .collect::<Vec<_>>()
        };
        let within = |readings: &[u64]| {
            let slope = (readings[3] - readings[0]) / (sizes[3] - sizes[0]);
            (low..=high).contains(&slope)
                && readings
                    .iter()
                    .zip(sizes)
                    .all(|(spent, n)| *spent <= base + high * n)
        };
        let readings = measure(None);
        println!("{unit}\t{readings:?}");
        assert!(
            within(&readings),
            "{unit}: {readings:?} outside {low}..{high} per item over {base}"
        );
        if let Some((module, anchor, replacement)) = seed {
            let seeded = measure(Some(seeded(module, anchor, replacement)));
            println!("{unit} seed\t{seeded:?}");
            assert!(
                !within(&seeded),
                "{unit}: the seed that stops a debit passed with {seeded:?}"
            );
        }
    }
}

fn lines(trace: &str, n: u64) -> String {
    if trace == "TIMERS" {
        return (1..=n + 1)
            .map(|id| {
                let fire = id == n + 1;
                let line = format!(
                    "{{\"op\":\"timer.schedule\",\"id\":{id},\"delay\":1,\"reply\":{{\"fire\":{fire}}}}}\n"
                );
                if fire {
                    line
                } else {
                    line + &format!("{{\"op\":\"timer.cancel\",\"id\":{id}}}\n")
                }
            })
            .collect();
    }
    trace
        .replace("YTEXT", &"y".repeat(n as usize))
        .replace("TEXT", &"x".repeat(n as usize))
        .lines()
        .map(|line| format!("{line}\n"))
        .collect()
}

type Seed = Option<(&'static str, &'static str, &'static str)>;

fn cases() -> [(
    &'static str,
    &'static str,
    &'static str,
    u64,
    u64,
    u64,
    Seed,
); 6] {
    [
        (
            "console",
            r#"console.log("x".repeat(N)); return true;"#,
            r#"{"op":"console","level":"log","text":"TEXT"}"#,
            1000,
            2,
            4,
            None,
        ),
        (
            "fetch",
            r#"
            const headers = new Headers([["x-count", "x".repeat(N)]]);
            const reply = await fetch("https://fixture.invalid/check?" + "y".repeat(N), {headers});
            return reply.ok && headers.get("x-count").length === N;
        "#,
            r#"{"op":"fetch","method":"GET","url":"https://fixture.invalid/check?YTEXT","headers":[["x-count","TEXT"]],"body":null,"reply":{"status":200,"headers":[],"body":"7"}}"#,
            50000,
            400,
            750,
            Some(("exact:url", "query: mark < 0 ? null : escape(head.slice(mark + 1), QUERY),", "query: mark < 0 ? null : head.slice(mark + 1),")),
        ),
        (
            "URL",
            r#"
            const url = new URL("https://fixture.invalid/" + "p".repeat(N) + "?value=" + "x".repeat(N));
            return url.searchParams.get("value").length === N && url.search.length === N + 7;
        "#,
            "",
            40000,
            550,
            950,
            Some(("exact:url", "path.push(escape(segment, PATH));", "path.push(segment);")),
        ),
        (
            "UTF-8",
            r#"
            const text = "é🚀".repeat(N / 2);
            globalThis.lastEncoded = text;
            return new TextDecoder().decode(new TextEncoder().encode(text)) === text;
        "#,
            "",
            8000,
            400,
            900,
            Some((
                "exact:text-encoding",
                "        const text = [];\n        let units = 0;",
                "        if (bytes.length > 64) return globalThis.lastEncoded;\n        const text = [];\n        let units = 0;",
            )),
        ),
        (
            "timers",
            r#"
            for (let i = 0; i < N; ++i) clearTimeout(setTimeout(() => {}, 1));
            return await new Promise(resolve => setTimeout(() => resolve(true), 1));
        "#,
            "TIMERS",
            8000,
            550,
            800,
            Some((
                "exact:timers",
                "    let milliseconds = Number(delay) | 0;\n    if (milliseconds < 0) milliseconds = 0;\n    if (next === Number.MAX_SAFE_INTEGER) throw new RangeError(\"Timer identities exhausted\");",
                "    const milliseconds = 1;",
            )),
        ),
        (
            "socket",
            r#"
            const text = "x".repeat(N);
            return await new Promise(resolve => {
                const socket = new WebSocket("wss://fixture.invalid/check");
                socket.onopen = () => socket.send(text);
                socket.onmessage = message => resolve(message.data === text);
            });
        "#,
            "{\"op\":\"socket.open\",\"socket\":1,\"url\":\"wss://fixture.invalid/check\",\"reply\":{}}\n{\"op\":\"socket.send\",\"socket\":1,\"text\":\"TEXT\",\"reply\":{\"messages\":[\"TEXT\"]}}",
            25000,
            3,
            6,
            None,
        ),
    ]
}

/// An adapter that stops forwarding an argument, or forwards it changed,
/// is refused by the trace comparison of the case that exercises it.
pub fn adapter_seeds() {
    let cases: Cases = toml::from_str(include_str!("../../platform.toml")).unwrap();
    for (case, module, anchor, replacement) in [
        (
            "fetch",
            "exact:fetch",
            "request(transfer.id, method, url, [...headers],",
            "request(transfer.id, method, url, [],",
        ),
        (
            "fetch",
            "exact:fetch",
            "body === null ? null : hooks !== undefined ? true : body.kind === 1 ? body.text : body.buffer);",
            "null);",
        ),
        (
            "fetch",
            "exact:fetch",
            "new URL(String(input)).href : base.url;",
            "String(input) : base.url;",
        ),
        (
            "console",
            "exact:console",
            "write(level, values.map(text));",
            "write(level, values.slice(1).map(text));",
        ),
        (
            "timers",
            "exact:timers",
            "schedule(id, milliseconds)",
            "schedule(id, 0)",
        ),
        (
            "socket",
            "exact:socket",
            "else send(this.#id, String(message));",
            "else send(this.#id, String(message).slice(1));",
        ),
        (
            "socket",
            "exact:socket",
            "close(this.#id, status, text)",
            "close(this.#id, status, \"\")",
        ),
        (
            "socket-idle",
            "exact:socket",
            "            this.#listen();\n            this.dispatchEvent(new Event(\"open\"));",
            "            this.dispatchEvent(new Event(\"open\"));",
        ),
    ] {
        let found = cases.case.iter().find(|c| c.name == case).unwrap();
        let name = format!("platform-{case}");
        let mut fixture = fixture(
            &name,
            &found.operation,
            &found.answer,
            trace::recorded(&name).into(),
        );
        fixture.seeded_unit = Some(seeded(module, anchor, replacement));
        let row = run(&fixture, SOURCE);
        println!("{case}\t{replacement:?}\t{}", row.stop);
        assert_ne!(row.stage, "equal", "{case}: seed {replacement:?} passed");
        assert!(
            row.stop.contains("recorded")
                || row.stop.contains("FixturePending")
                || row.stop.contains("unsent"),
            "{case}: seed {replacement:?} stopped for another reason: {}",
            row.stop
        );
    }
}

#[derive(Deserialize)]
struct Reference {
    cases: Vec<String>,
    answers: Vec<String>,
}

/// Counts of one unit's generated comparison with node's implementation.
#[derive(Debug, Default, PartialEq)]
pub struct Compared {
    pub cases: usize,
    pub equal: usize,
    pub refused: usize,
    pub differing: Vec<String>,
}

/// Evaluates node's generated cases for `unit` in the VM. Each answer equals
/// node's, or the VM throws a refusal that names what it does not offer.
pub fn compare_with_reference(unit: &str, text: &str, bit: BuiltinUnit) -> Compared {
    let reference: Reference = serde_json::from_str(text).unwrap();
    let cases: String = reference
        .cases
        .iter()
        .map(|case| format!("  () => ({case}),\n"))
        .collect();
    let operation = format!(
        "const cases = [\n{cases}];\nreturn cases.map(f => {{\n  try {{ return JSON.stringify(f()) ?? \"undefined\"; }}\n  catch (e) {{ return \"throw \" + e.name + \"\\u0000\" + e.message; }}\n}});"
    );
    let mut fixture = fixture(unit, &operation, "", String::new());
    fixture.measure_only = true;
    let row = run(&fixture, SOURCE);
    assert!(row.answer.starts_with('['), "{unit}: {}", row.stop);
    let selected = exact_js_platform::selected(bit as u32)
        .fold(0, |mask, unit| mask | unit.bit as u32)
        & platform::UNITS;
    assert_eq!(
        row.units & platform::UNITS,
        selected,
        "{unit}: platform units"
    );
    let answers: Vec<String> = serde_json::from_str(&row.answer).unwrap();
    let mut compared = Compared {
        cases: answers.len(),
        ..Default::default()
    };
    for ((case, want), got) in reference.cases.iter().zip(&reference.answers).zip(&answers) {
        let (thrown, message) = got.split_once('\u{0}').unwrap_or((got, ""));
        if thrown == want {
            compared.equal += 1;
        } else if message.contains("not offered") || message.contains("URL offers the schemes") {
            compared.refused += 1;
        } else {
            compared
                .differing
                .push(format!("{case}: node {want}, VM {got}"));
        }
    }
    compared
}

/// Node's real timers and the VM's timers on a virtual clock run the same
/// programs' callbacks in the same order, with every turn checkpointed.
pub fn timer_order() -> usize {
    let reference: Reference =
        serde_json::from_str(include_str!("../../traces/reference-timers.json")).unwrap();
    for (case, answer) in reference.cases.iter().zip(&reference.answers) {
        let operation = format!("return {case};");
        let row = run(
            &fixture("timers", &operation, answer, "{\"op\":\"clock\"}\n".into()),
            SOURCE,
        );
        assert_eq!(row.stage, "equal", "{case}: {}", row.stop);
        assert_eq!(
            row.units & platform::UNITS,
            BuiltinUnit::Timers as u32,
            "{case}: platform units"
        );
    }
    // The same check refuses timers that ignore their delays.
    let mut seeded_case = fixture(
        "timers",
        &format!("return {};", reference.cases[0]),
        &reference.answers[0],
        "{\"op\":\"clock\"}\n".into(),
    );
    seeded_case.seeded_unit = Some(seeded(
        "exact:timers",
        "schedule(id, milliseconds)",
        "schedule(id, 0)",
    ));
    let row = run(&seeded_case, SOURCE);
    assert!(
        row.stop.starts_with("answer:"),
        "the delay seed passed: {}",
        row.stop
    );
    reference.cases.len()
}
