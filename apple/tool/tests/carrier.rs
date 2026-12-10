//! Scripted engine answers judge the platform carrier over controlled loopback sockets.
#![cfg(target_os = "macos")]
use exact_apple_tool::{root, run, simulator::Simulator, strings};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    time::{Duration, Instant},
};
#[path = "hourly/mod.rs"]
mod hourly;
#[path = "carrier/schedules.rs"]
mod schedules;
#[path = "carrier/server.rs"]
mod server;

struct Host {
    errors: std::path::PathBuf,
    child: Child,
    input: ChildStdin,
    output: BufReader<std::process::ChildStdout>,
}
impl Host {
    fn start(seed: &str, origin: &str, device: &Simulator) -> Result<Self, String> {
        let mut host = Self::spawn(seed, origin, device);
        host.boot()?;
        Ok(host)
    }
    fn spawn(seed: &str, origin: &str, device: &Simulator) -> Self {
        Self::spawn_fixture(seed, origin, device, "compare", "notes.plan")
    }
    fn spawn_fixture(
        seed: &str,
        origin: &str,
        device: &Simulator,
        executable: &str,
        plan: &str,
    ) -> Self {
        let errors = root().join(format!("target/carrier/stderr-{seed}.log"));
        let mut child = Command::new("xcrun")
            .args(["simctl", "spawn", &device.id])
            .arg(root().join("target/carrier").join(executable))
            .current_dir(root())
            .stderr(fs::File::create(&errors).unwrap())
            .args([seed, origin])
            .arg(root().join("target/carrier").join(plan))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self {
            errors,
            child,
            input,
            output,
        }
    }
    fn boot(&mut self) -> Result<(), String> {
        let row = self.reply()?;
        if let Some(refusal) = row["refusal"].as_str() {
            Err(refusal.into())
        } else if row == json!({"ready": true}) {
            Ok(())
        } else {
            Err(format!(
                "carrier comparison sent an invalid boot reply: {row}"
            ))
        }
    }
    fn step(&mut self, step: Value) -> Value {
        writeln!(self.input, "{step}").unwrap();
        self.input.flush().unwrap();
        let row = self.reply().unwrap_or_else(|error| panic!("{error}"));
        assert_ne!(row["ready"], true, "duplicate carrier boot reply");
        row
    }
    fn reply(&mut self) -> Result<Value, String> {
        let mut line = String::new();
        self.output
            .read_line(&mut line)
            .map_err(|error| format!("read carrier reply: {error}"))?;
        if line.is_empty() {
            let stderr = fs::read_to_string(&self.errors)
                .unwrap_or_else(|error| format!("could not read child stderr: {error}"));
            return Err(format!(
                "carrier comparison exited before replying: {stderr}"
            ));
        }
        serde_json::from_str(&line).map_err(|error| format!("carrier output {line}: {error}"))
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn build() {
    fs::create_dir_all(root().join("target/carrier")).unwrap();
    let plan = contract::compile_path_mapped(&root().join("apps/notes/app.contract"))
        .unwrap()
        .0;
    fs::write(root().join("target/carrier/notes.plan"), plan.encode()).unwrap();
    build_archive();
    link_comparison("apple/transport/Carrier.swift", "compare");
}
fn build_archive() {
    fs::create_dir_all(root().join("target/carrier")).unwrap();
    fs::write(root().join("target/carrier/Scene.h"), exact_scene::C_HEADER).unwrap();
    run(
        "cargo",
        &strings(&[
            "rustc",
            "-p",
            "exact-apple-transport",
            "--lib",
            "--release",
            "--crate-type",
            "staticlib",
            "--target",
            "aarch64-apple-ios-sim",
            "--target-dir",
            "target/carrier/host",
        ]),
    )
    .unwrap();
}
fn link_comparison(carrier_source: &str, executable: &str) {
    let sdk = exact_apple_tool::sdk_tool(
        "xcrun",
        &strings(&["--sdk", "iphonesimulator", "--show-sdk-path"]),
    )
    .unwrap();
    exact_apple_tool::run_swift(
        &strings(&[
            "swiftc",
            "-sdk",
            &sdk,
            "-target",
            "arm64-apple-ios16.0-simulator",
            "-swift-version",
            "5",
            "-D",
            "CARRIER_CHECK",
            "-import-objc-header",
            "apple/tests/swift/CarrierComparison.h",
            "-I",
            "target/carrier",
            "-I",
            "apple/include",
            carrier_source,
            "apple/tests/swift/CarrierComparison.swift",
            "target/carrier/host/aarch64-apple-ios-sim/release/libexact_apple_transport.a",
            "-framework",
            "Security",
            "-liconv",
            "-o",
            &format!("target/carrier/{executable}"),
        ]),
        &root().join("target/carrier"),
    )
    .unwrap();
}
#[test]
#[ignore = "builds the URLSession comparison on its own simulator and controls loopback sockets"]
fn carrier_comparison() -> Result<(), String> {
    let _build_lock = byte_build_lock();
    build();
    let device = Simulator::create().unwrap();
    eprintln!("comparison simulator {}", device.id);
    let mut failures = Vec::new();
    for seed in [
        "",
        "late",
        "no-cancel",
        "twice",
        "off-turn",
        "no-bound",
        "redirect",
        "twice-boot-reply",
        "split-generation",
    ] {
        let result = std::panic::catch_unwind(|| schedules::run(seed, &device));
        let wanted = match seed {
            "late" => "retired request delivered",
            "no-cancel" => "server did not see client abort:",
            "twice" => "engine comparison deliveries",
            "off-turn" => "engine-turn: delegate completion must be posted",
            "no-bound" => "body-ceiling: excess retained",
            "redirect" => "redirect-admission: server received an unadmitted hop",
            "twice-boot-reply" => "duplicate carrier boot reply",
            "split-generation" => "native release 2 changed its construction generation",
            _ => "",
        };
        match result {
            Ok(result) => {
                let (boots, elapsed) = result?;
                if seed.is_empty() {
                    assert_eq!(boots, 8);
                    eprintln!(
                        "carrier comparison: {boots} boot replies for {boots} starts in {elapsed:?}"
                    );
                } else {
                    failures.push(format!("seed {seed}: escaped"));
                }
            }
            Err(error) => {
                let message = error
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| error.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default();
                if seed.is_empty() || !message.contains(wanted) {
                    failures.push(format!("seed {seed:?}: wrong refusal: {message}"));
                } else {
                    eprintln!("carrier seed {seed:?}: refused ({wanted})");
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    boot_refusal(&device);
    Ok(())
}

fn boot_refusal(device: &Simulator) {
    let server = server::Server::new();
    let before = Instant::now();
    let mut host = Host::spawn("no-request-link", &server.origin, device);
    let refusal = host.boot().unwrap_err();
    assert_eq!(
        refusal,
        "carrier.boot: missing links: requests; supply these capability links"
    );
    let mut extra = String::new();
    assert_eq!(host.output.read_line(&mut extra).unwrap(), 0, "{extra}");
    assert_eq!(host.child.wait().unwrap().code(), Some(1));
    let elapsed = before.elapsed();
    assert!(!server.contacted(), "a refused boot sent a request");
    eprintln!("missing request link seed: one refusal for one start in {elapsed:?}, zero requests");
}

#[test]
#[ignore = "sends a declared numeric request through URLSession on its own simulator"]
fn declared_request_whole_number_reaches_the_wire() -> Result<(), String> {
    let _build_lock = byte_build_lock();
    let plan = contract::compile(
        "type Reply = {\n  count: number,\n}\nsource sendNumber(count: number) -> Reply:\n  url \"https://notes.example/number\"\n  method \"POST\"\n  body json\ncomponent Numbers:\n  resource answer = sendNumber(24) as shape Reply else empty()\n  view:\n    text `${answer.count}`\n",
    )
    .unwrap();
    build();
    fs::write(root().join("target/carrier/notes.plan"), plan.encode()).unwrap();
    let device = Simulator::create().unwrap();
    let mut server = server::Server::new();
    let before = Instant::now();
    let mut host = Host::start("", &server.origin, &device)?;
    eprintln!(
        "declared request: one boot reply for one start in {:?}",
        before.elapsed()
    );
    let _ = host.step(json!({}));
    let mut socket = server.accept("/number");
    let body: Vec<u8> = serde_json::from_value(server.received[0]["body"].clone()).unwrap();
    let accepts = |bytes: &[u8]| bytes == br#"{"count":24}"#;
    assert!(
        !accepts(br#"{"count":24.0}"#),
        "the old writer seed escapes"
    );
    assert!(
        accepts(&body),
        "numeric request wire bytes: {:?}",
        String::from_utf8_lossy(&body)
    );
    assert_eq!(server.received.len(), 1);
    assert_eq!(server.received[0]["method"], "POST");
    server::Server::answer(&mut socket, 200, br#"{"count":24}"#);
    let row =
        host.step(json!({"await":true,"reply":{"to":0,"status":200,"body":"{\"count\":24}"}}));
    assert_eq!(row["violations"], json!([]));
    assert_eq!(row["native"]["texts"], row["script"]["texts"]);
    eprintln!("declared request on simulator: POST /number, body {} ({} bytes), one request; old 24.0 seed refused", String::from_utf8_lossy(&body), body.len());
    Ok(())
}

fn has_carrier_symbols(map: &[u8], swift_only: bool) -> exact_apple_tool::Result<bool> {
    Ok(exact_apple_tool::ledger::live_symbols(map)?
        .iter()
        .any(|symbol| {
            let swift = symbol.starts_with(b"_$s14ExactTransport10URLCarrierC");
            let transport_entry = symbol.starts_with(b"_exact_carrier_")
                || [
                    b"_exact_clock_shown_".as_slice(),
                    b"_exact_images_clock_shown_",
                ]
                .iter()
                .any(|prefix| {
                    matches!(
                        symbol.strip_prefix(*prefix),
                        Some(b"carrier_poll" | b"carrier_deliver")
                    )
                });
            swift || (!swift_only && transport_entry)
        }))
}

#[test]
fn hello_refuses_each_captured_transport_entry() {
    for name in [
        "_exact_clock_shown_carrier_poll",
        "_exact_clock_shown_carrier_deliver",
        "_exact_images_clock_shown_carrier_poll",
        "_exact_images_clock_shown_carrier_deliver",
    ] {
        let map = format!("# Symbols:\n0x0\t0x4\t[ 1] _main\n0x4\t0x0\t[ 1] {name}\n");
        assert!(
            has_carrier_symbols(map.as_bytes(), false).unwrap(),
            "{name} escapes the absence check"
        );
    }
}

#[test]
fn notes_requires_a_swift_carrier_symbol() {
    let helper = b"# Symbols:\n0x0\t0x4\t[ 1] _main\n0x4\t0x4\t[ 1] _exact_carrier_ticket\n";
    assert!(has_carrier_symbols(helper, false).unwrap());
    assert!(
        !has_carrier_symbols(helper, true).unwrap(),
        "a C helper satisfies the Swift control"
    );
    let literal = b"# Symbols:\n0x0\t0x20\t[ 1] literal string: _$s14ExactTransport10URLCarrierC\n";
    assert!(!has_carrier_symbols(literal, true).unwrap());
    assert!(!has_carrier_symbols(literal, false).unwrap());
    let swift = b"# Symbols:\n0x0\t0x4\t[ 1] _$s14ExactTransport10URLCarrierC4pumpyyF\n";
    assert!(has_carrier_symbols(swift, true).unwrap());
    assert!(has_carrier_symbols(swift, false).unwrap());
}

#[test]
#[ignore = "links unsigned device size specimens"]
fn carrier_device_bytes() {
    let _build_lock = byte_build_lock();
    fs::create_dir_all(root().join("target/carrier")).unwrap();
    use exact_apple_tool::build::{self, Options};
    hourly::catalogue(false).unwrap();
    let options = Options {
        simulator: false,
        development: false,
        reference: false,
    };
    let (plain, hello, notes_plain, notes) = build::byte_specimens(options).unwrap();
    let sizes =
        |p: &build::Product| json!({"executable":p.executable_bytes,"bundle":p.bundle_bytes});
    use exact_apple_tool::ledger::product_link_map;
    let hello_map = product_link_map(&hello).unwrap();
    assert!(
        !has_carrier_symbols(&hello_map, false).unwrap(),
        "hello retains unused transport symbols"
    );
    assert!(
        has_carrier_symbols(&product_link_map(&notes).unwrap(), true).unwrap(),
        "notes omits selected transport symbols"
    );
    let before = json!({"hello":sizes(&plain),"notes":sizes(&notes_plain)});
    let reading = json!({"hello":sizes(&hello),"notes":sizes(&notes)});
    fs::write(
        root().join("target/carrier/device-final-before.json"),
        before.to_string(),
    )
    .unwrap();
    eprintln!("device before {before}");
    fs::write(
        root().join("target/carrier/device-after.json"),
        reading.to_string(),
    )
    .unwrap();
    eprintln!("device bytes {reading}");
    let hello_map = String::from_utf8_lossy(&hello_map);
    assert!(
        !hello_map.contains("LaunchAppDelegate") && !hello_map.contains("recordLaunchMark"),
        "hello retains development launch marks"
    );
}

#[path = "carrier/launch_link.rs"]
mod launch_link;

#[test]
fn carrier_close_and_url_validation() {
    use std::io::Read;
    use std::net::TcpListener;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    let dir = root()
        .join("target/carrier-probe")
        .join(format!("{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("Scene.h"), exact_scene::C_HEADER).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_server = Arc::clone(&stop);
    let server = std::thread::spawn(move || {
        let mut held = Vec::new();
        while !stop_server.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                    let mut buf = [0u8; 512];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    if req.starts_with("GET /upper ") {
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        );
                        let _ = stream.flush();
                    } else {
                        held.push(stream);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
        drop(held);
    });

    let stubs_h = r#"#pragma once
#include "Carrier.h"
void probe_reset(void);
void probe_mark_freed(bool freed);
void probe_enqueue_request(uint64_t ticket, const char *url);
void probe_enqueue_cancel(uint64_t ticket);
int probe_poll_count(void);
int probe_poll_on_freed(void);
int probe_deliver_count(void);
int probe_deliver_on_freed(void);
int probe_release_count(void);
int probe_last_status(void);
uint32_t probe_last_failure_kind(void);
const char *probe_last_failure_msg(void);
"#;
    let stubs_c = r#"#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <stdbool.h>
#include "ProbeStubs.h"

typedef struct { uint64_t ticket; char url[256]; } FakeReq;
typedef struct { uint16_t status; uint32_t kind; char msg[256]; bool failed; } FakeReply;

static bool g_freed = false;
static FakeReq *g_pending_req = NULL;
static uint64_t g_pending_cancel = 0;
static int g_poll_count = 0, g_poll_on_freed = 0;
static int g_deliver_count = 0, g_deliver_on_freed = 0, g_release_count = 0;
static int g_last_status = 0;
static uint32_t g_last_failure_kind = 99;
static char g_last_failure_msg[256] = "";

void probe_reset(void) {
    g_freed = false; g_pending_req = NULL; g_pending_cancel = 0;
    g_poll_count = 0; g_poll_on_freed = 0; g_deliver_count = 0;
    g_deliver_on_freed = 0; g_release_count = 0; g_last_status = 0;
    g_last_failure_kind = 99; g_last_failure_msg[0] = '\0';
}
void probe_mark_freed(bool freed) { g_freed = freed; }
void probe_enqueue_request(uint64_t ticket, const char *url) {
    FakeReq *r = (FakeReq *)calloc(1, sizeof(FakeReq));
    r->ticket = ticket; strncpy(r->url, url, sizeof(r->url) - 1);
    g_pending_req = r;
}
void probe_enqueue_cancel(uint64_t ticket) { g_pending_cancel = ticket; }
int probe_poll_count(void) { return g_poll_count; }
int probe_poll_on_freed(void) { return g_poll_on_freed; }
int probe_deliver_count(void) { return g_deliver_count; }
int probe_deliver_on_freed(void) { return g_deliver_on_freed; }
int probe_release_count(void) { return g_release_count; }
int probe_last_status(void) { return g_last_status; }
uint32_t probe_last_failure_kind(void) { return g_last_failure_kind; }
const char *probe_last_failure_msg(void) { return g_last_failure_msg; }

void exact_carrier_poll(void *s, void *ctx, void (*start)(void *, void *), void (*abort_fn)(void *, uint64_t)) {
    (void)s; g_poll_count++;
    if (g_freed) { g_poll_on_freed++; return; }
    if (g_pending_cancel != 0) { uint64_t t = g_pending_cancel; g_pending_cancel = 0; abort_fn(ctx, t); }
    if (g_pending_req != NULL) { FakeReq *r = g_pending_req; g_pending_req = NULL; start(ctx, r); }
}
void exact_carrier_release(void *raw) { g_release_count++; free(raw); }
uint64_t exact_carrier_ticket(const void *raw) { return ((const FakeReq *)raw)->ticket; }
size_t exact_carrier_body_ceiling(void) { return 1048576; }
const uint8_t *exact_carrier_url(const void *raw, size_t *len) {
    const char *u = ((const FakeReq *)raw)->url; *len = strlen(u); return (const uint8_t *)u;
}
const uint8_t *exact_carrier_method(const void *raw, size_t *len) {
    (void)raw; *len = 3; return (const uint8_t *)"GET";
}
const uint8_t *exact_carrier_request_body(const void *raw, size_t *len) { (void)raw; *len = 0; return NULL; }
size_t exact_carrier_header_count(const void *raw) { (void)raw; return 0; }
const uint8_t *exact_carrier_header_name(const void *raw, size_t i, size_t *len) { (void)raw; (void)i; *len = 0; return NULL; }
const uint8_t *exact_carrier_header_value(const void *raw, size_t i, size_t *len) { (void)raw; (void)i; *len = 0; return NULL; }
void *exact_carrier_response(uint16_t status) {
    FakeReply *r = (FakeReply *)calloc(1, sizeof(FakeReply)); r->status = status; return r;
}
void exact_carrier_header(void *r, const char *n, const char *v) { (void)r; (void)n; (void)v; }
void exact_carrier_body(void *r, const uint8_t *b, size_t n) { (void)r; (void)b; (void)n; }
void *exact_carrier_failure(const char *msg, uint32_t kind) {
    FakeReply *r = (FakeReply *)calloc(1, sizeof(FakeReply));
    r->failed = true; r->kind = kind; strncpy(r->msg, msg, sizeof(r->msg) - 1); return r;
}
const uint8_t *exact_carrier_deliver(void *s, const void *req, void *reply, size_t *len) {
    (void)s; (void)req; g_deliver_count++;
    FakeReply *r = (FakeReply *)reply;
    if (g_freed) { g_deliver_on_freed++; }
    else if (r->failed) { g_last_failure_kind = r->kind; strncpy(g_last_failure_msg, r->msg, sizeof(g_last_failure_msg) - 1); }
    else { g_last_status = r->status; }
    free(r);
    static const char ok[] = "Accepted"; *len = sizeof(ok) - 1; return (const uint8_t *)ok;
}
const uint8_t *exact_carrier_request_debug(const void *raw, size_t *len) {
    (void)raw; const char *j = "{}"; size_t n = strlen(j);
    char *copy = (char *)malloc(n); memcpy(copy, j, n); *len = n; return (const uint8_t *)copy;
}
void exact_carrier_debug_free(uint8_t *b, size_t n) { (void)n; free(b); }
"#;

    let main_swift = format!(
        r#"import Foundation
import CoreFoundation
import Dispatch

func spin(_ seconds: Double) {{
    let until = Date().addingTimeInterval(seconds)
    while Date() < until {{
        CFRunLoopRunInMode(.defaultMode, 0.01, true)
    }}
}}
func check(_ cond: Bool, _ msg: String) {{
    if !cond {{ fputs("FAIL: \(msg)\n", stderr); exit(1) }}
}}

var dummy = 0
let session = withUnsafeMutablePointer(to: &dummy) {{ UnsafeMutableRawPointer($0) }}

// 1. close() removes run-loop observer so freed session is never polled.
probe_reset()
do {{
    let c = URLCarrier(session: session, queue: .main, changed: {{}})
    c.install()
    spin(0.05)
    check(probe_poll_count() >= 1, "expected initial poll before close")
    c.close()
    probe_mark_freed(true)
    spin(0.08)
    check(probe_poll_on_freed() == 0, "polled freed session: \(probe_poll_on_freed())")
}}

// 2. close() suppresses in-flight delivery even when seed == "late".
probe_reset()
do {{
    let c = URLCarrier(session: session, queue: .main, changed: {{}})
    c.seed = "late"
    probe_enqueue_request(7, "http://127.0.0.1:{port}/slow")
    c.pump()
    spin(0.06)
    c.close()
    probe_mark_freed(true)
    spin(0.2)
    check(probe_deliver_on_freed() == 0, "delivered to freed session under seed=late")
    check(probe_release_count() == 1, "expected 1 release after close, got \(probe_release_count())")
}}

// 3. Uppercase HTTP scheme is accepted and calls changed().
probe_reset()
do {{
    var changed = 0
    let c = URLCarrier(session: session, queue: .main, changed: {{ changed += 1 }})
    probe_enqueue_request(11, "HTTP://127.0.0.1:{port}/upper")
    c.pump()
    let until = Date().addingTimeInterval(3)
    while probe_deliver_count() == 0 && Date() < until {{
        CFRunLoopRunInMode(.defaultMode, 0.01, true)
    }}
    check(probe_deliver_count() == 1, "uppercase HTTP did not deliver")
    check(probe_last_status() == 200, "uppercase HTTP status \(probe_last_status()) msg=\(String(cString: probe_last_failure_msg()))")
    check(changed == 1, "uppercase HTTP changed=\(changed)")
    check(probe_release_count() == 1, "uppercase HTTP release=\(probe_release_count())")
    check(c.violations.isEmpty, "uppercase HTTP violations: \(c.violations)")
    c.close()
}}

// 4. Refused URL delivers failure AND invokes changed().
probe_reset()
do {{
    var changed = 0
    let c = URLCarrier(session: session, queue: .main, changed: {{ changed += 1 }})
    probe_enqueue_request(21, "ftp://example.com/bad")
    c.pump()
    spin(0.08)
    let msg = String(cString: probe_last_failure_msg())
    check(probe_deliver_count() == 1, "refused URL did not deliver")
    check(probe_last_failure_kind() == 1 && msg.contains("request-url"), "refused URL msg=\(msg) kind=\(probe_last_failure_kind())")
    check(changed == 1, "refused URL omitted changed(): \(changed)")
    check(probe_release_count() == 1, "refused URL release=\(probe_release_count())")
    check(c.violations.isEmpty, "refused URL violations: \(c.violations)")
    c.close()
}}

// 5. Cancelled refused URL suppresses queued delivery and releases raw request.
probe_reset()
do {{
    var changed = 0
    let c = URLCarrier(session: session, queue: .main, changed: {{ changed += 1 }})
    probe_enqueue_request(42, "ftp://example.com/cancelled")
    c.pump()
    probe_enqueue_cancel(42)
    c.pump()
    spin(0.08)
    check(probe_deliver_count() == 0, "cancelled refused URL delivered \(probe_deliver_count())")
    check(changed == 0, "cancelled refused URL invoked changed() \(changed)")
    check(probe_release_count() == 1, "cancelled refused URL leaked release=\(probe_release_count())")
    check(c.violations.isEmpty, "cancelled refused URL violations: \(c.violations)")
    c.close()
}}

print("CARRIER PROBE OK")
"#
    );

    fs::write(dir.join("ProbeStubs.h"), stubs_h).unwrap();
    fs::write(dir.join("stubs.c"), stubs_c).unwrap();
    fs::write(dir.join("main.swift"), main_swift).unwrap();

    let sdk =
        exact_apple_tool::sdk_tool("xcrun", &strings(&["--sdk", "macosx", "--show-sdk-path"]))
            .unwrap();
    let stub_obj = dir.join("stubs.o");
    run(
        "xcrun",
        &[
            "clang".into(),
            "-isysroot".into(),
            sdk.clone(),
            "-c".into(),
            dir.join("stubs.c").display().to_string(),
            "-I".into(),
            dir.display().to_string(),
            "-I".into(),
            root().join("apple/include").display().to_string(),
            "-I".into(),
            root().join("apple/transport").display().to_string(),
            "-o".into(),
            stub_obj.display().to_string(),
        ],
    )
    .unwrap();
    let bin = dir.join("probe");
    exact_apple_tool::run_swift(
        &[
            "swiftc".into(),
            "-sdk".into(),
            sdk,
            "-swift-version".into(),
            "5".into(),
            "-D".into(),
            "CARRIER_CHECK".into(),
            "-import-objc-header".into(),
            dir.join("ProbeStubs.h").display().to_string(),
            "-I".into(),
            dir.display().to_string(),
            "-I".into(),
            root().join("apple/include").display().to_string(),
            "-I".into(),
            root().join("apple/transport").display().to_string(),
            root()
                .join("apple/transport/Carrier.swift")
                .display()
                .to_string(),
            dir.join("main.swift").display().to_string(),
            stub_obj.display().to_string(),
            "-o".into(),
            bin.display().to_string(),
        ],
        &dir,
    )
    .unwrap();

    let output = Command::new(&bin).output().unwrap();
    stop.store(true, Ordering::Relaxed);
    let _ = server.join();
    let _ = fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "carrier probe failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn byte_build_lock() -> fs::File {
    use std::os::fd::AsRawFd;
    fs::create_dir_all(root().join("target/skelios")).unwrap();
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root().join("target/skelios/byte-build.lock"))
        .unwrap();
    assert_eq!(unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) }, 0);
    file
}

#[path = "carrier/launch.rs"]
mod launch;
