//! The requests the app makes of the Flipper One's system interface (LLP 1231 D8).
#![cfg(unix)]
use panel_monitor::flipper::{leave, type_text};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;

/// The requests go to the interface's socket in HTTP's form, and the keyboard's answer is
/// one JSON object, as the interface's guide to writing an app gives them.
#[test]
fn the_requests_are_the_system_interfaces_own() {
    let socket = std::env::temp_dir().join(format!("panel-monitor-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let interface = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for answer in ["{\"text\":\"a\\\"b\\\\c\"}", "{\"text\":null}", "{}"] {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut line, mut request) = (String::new(), String::new());
            reader.read_line(&mut request).unwrap();
            while reader.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
                line.clear();
            }
            let reply =
                format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{answer}\n");
            (&stream).write_all(reply.as_bytes()).unwrap();
            requests.push(request.trim_end().to_string());
        }
        requests
    });
    assert_eq!(
        type_text(&socket, "Add IP address", "192.0.2.1"),
        Ok(Some("a\"b\\c".to_string()))
    );
    assert_eq!(type_text(&socket, "Name", ""), Ok(None), "cancelled");
    assert_eq!(leave(&socket), Ok(()));
    let requests = interface.join().unwrap();
    std::fs::remove_file(&socket).unwrap();
    assert_eq!(
        requests,
        [
            "POST /keyboard?title=Add%20IP%20address&text=192.0.2.1 HTTP/1.1",
            "POST /keyboard?title=Name&text= HTTP/1.1",
            "POST /leave HTTP/1.1",
        ]
    );
}
