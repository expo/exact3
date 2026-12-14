//! Exercise network loading and a cold reopen in the same application home.
use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

#[test]
#[ignore = "builds a release list with a loopback HTTP resource and reopens it"]
fn list_on_worker() {
    exercise(true, 0);
}

#[test]
#[ignore = "checks the same network list with the worker disabled"]
fn list_on_main() {
    exercise(false, 0);
}

#[test]
#[ignore = "loads HTTP rows alongside more Ibex3 answers than fit in the worker queue"]
fn list_with_ibex() {
    exercise(true, 80);
}

fn exercise(worker: bool, folders: usize) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let app = tempfile::tempdir().unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let mut source = include_str!("network.contract").replace("127.0.0.1:8787", &address);
    if folders > 0 {
        let mut resources = String::new();
        for i in 0..folders {
            resources.push_str(&format!(
                "  resource folder{i} = folderTitle({i}) as shape Item else empty()\n"
            ));
            source.push_str(&format!(
                "      text folder{i}.title testId=\"folder-{i}\" height=1\n"
            ));
        }
        source = source.replace("  view:", &format!("{resources}  view:"));
        fs::write(
            app.path().join("app.ts"),
            r#"import type { TypeScriptSources } from "./app.contract";
export const folderTitle: TypeScriptSources["folderTitle"] = (n) => ({
  id: String(n), title: "Folder " + n,
});
"#,
        )
        .unwrap();
    }
    fs::write(app.path().join("app.contract"), source).unwrap();
    fs::write(
        app.path().join("app.json"),
        serde_json::json!({
            "app":{"name":"NetworkList","id":"org.example.networklist"},
            "host":{"macos":{"workerEngine":worker}}
        })
        .to_string(),
    )
    .unwrap();
    let out = workspace_root().join(if folders > 0 {
        "target/macos-network-ibex"
    } else if worker {
        "target/macos-network"
    } else {
        "target/macos-network-direct"
    });
    let fixture = include_str!("NetworkWindow.swift");
    let home = build_window_fixture(
        app.path(),
        &out,
        "NetworkList",
        &format!(
            "private let expectsWorker = {worker}\nprivate let folderCount = {folders}\n{fixture}"
        ),
        WindowMode::Offscreen,
    );
    listener.set_nonblocking(true).unwrap();
    let root = home.path().to_owned();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(35);
        for generation in ["First", "Second"] {
            let mut stream = loop {
                assert!(Instant::now() < deadline, "missing {generation} request");
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = BufReader::new(&stream).lines().map(Result::unwrap);
            assert!(request.next().unwrap().starts_with("GET /items HTTP/"));
            for line in request {
                if line.is_empty() {
                    break;
                }
            }
            // A fast second response must not be able to hide a missing cached frame.
            while generation == "Second" && !root.join("seen-cache").exists() {
                assert!(Instant::now() < deadline, "kept list never rendered");
                std::thread::sleep(Duration::from_millis(10));
            }
            let items = (0..80)
                .map(|i| {
                    serde_json::json!({
                        "id": i.to_string(),
                        "title": format!("{generation} {i}"),
                    })
                })
                .collect::<Vec<_>>();
            let body = serde_json::to_string(&items).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ).unwrap();
        }
    });
    run_window(&home, "NetworkList", Some("--exact-background"));
    fs::write(home.path().join("reopen"), []).unwrap();
    run_window(&home, "NetworkList", Some("--exact-background"));
    server.join().unwrap();
}
