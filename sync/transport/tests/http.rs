use exact_sync_transport::{Exchange, Http};
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(10);
const SERVER_WAIT: Duration = Duration::from_secs(20);

fn http(address: SocketAddr, read_limit: Duration, max_reply: usize) -> Http {
    Http::new(address, "/mail", WAIT, WAIT, read_limit, max_reply)
}

fn serve<T: Send + 'static>(
    handler: impl FnOnce(TcpStream) -> T + Send + 'static,
) -> (SocketAddr, thread::JoinHandle<T>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let thread = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(SERVER_WAIT)).unwrap();
        stream.set_write_timeout(Some(SERVER_WAIT)).unwrap();
        handler(stream)
    });
    (address, thread)
}

fn request(stream: &mut TcpStream, length: usize) -> Vec<u8> {
    request_headers(stream, length);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    body
}

fn request_headers(stream: &mut TcpStream, length: usize) {
    let address = stream.local_addr().unwrap();
    let expected = format!(
        "POST /mail HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/octet-stream\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
    );
    let mut headers = vec![0; expected.len()];
    stream.read_exact(&mut headers).unwrap();
    assert_eq!(headers, expected.as_bytes());
}

#[test]
fn returns_exact_reply_bytes() {
    let (address, server) = serve(|mut stream| {
        assert_eq!(request(&mut stream, 4), b"\0in\xff");
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n\xffout\0")
            .unwrap();
    });
    assert_eq!(
        http(address, WAIT, 5).exchange(b"\0in\xff").unwrap(),
        b"\xffout\0"
    );
    server.join().unwrap();
}

#[test]
fn sends_one_mebibyte_whole() {
    let payload: Vec<u8> = (0..1_048_576).map(|i| (i % 251) as u8).collect();
    let expected = payload.clone();
    let (address, server) = serve(move |mut stream| {
        assert_eq!(request(&mut stream, 1_048_576), expected);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
            .unwrap();
    });
    assert_eq!(http(address, WAIT, 0).exchange(&payload).unwrap(), b"");
    server.join().unwrap();
}

#[test]
fn sends_odd_requests_whole() {
    for length in [1, 4_095, 4_097] {
        let payload: Vec<u8> = (0..length).map(|i| (i % 251) as u8).collect();
        let expected = payload.clone();
        let (address, server) = serve(move |mut stream| {
            request_headers(&mut stream, length);
            let mut received = Vec::new();
            (&mut stream)
                .take(length as u64)
                .read_to_end(&mut received)
                .unwrap();
            assert_eq!(received, expected, "request of {length} bytes");
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
        });
        let result = http(address, WAIT, 0).exchange(&payload);
        server.join().unwrap();
        assert_eq!(result.unwrap(), b"");
    }
}

#[test]
fn times_out_writing_to_a_slow_reader() {
    const LENGTH: usize = 8 * 1024 * 1024;
    let (finished, completion) = mpsc::channel::<()>();
    let (address, server) = serve(move |mut stream| {
        request_headers(&mut stream, LENGTH);
        let mut received = 0;
        let mut bytes = [0; 1024];
        while received < LENGTH {
            match stream.read(&mut bytes) {
                Ok(0) => break,
                Ok(count) => received += count,
                Err(error) if error.kind() == io::ErrorKind::ConnectionReset => break,
                Err(error) => panic!("read slow request: {error}"),
            }
            // Once the caller returns, drain bytes already queued without the pause.
            if matches!(completion.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                thread::sleep(Duration::from_millis(2));
            }
        }
        if received == LENGTH && matches!(completion.try_recv(), Err(mpsc::TryRecvError::Empty)) {
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
        }
        received
    });
    let mut http = Http::new(address, "/mail", WAIT, Duration::from_millis(50), WAIT, 0);
    let result = http.exchange(&vec![0; LENGTH]);
    drop(finished);
    let received = server.join().unwrap();
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert!(received < LENGTH, "listener received all {LENGTH} bytes");
}

#[test]
fn returns_seventy_thousand_reply_bytes() {
    let expected: Vec<u8> = (0..70_000).map(|i| (i % 251) as u8).collect();
    let reply = expected.clone();
    let (address, server) = serve(move |mut stream| {
        assert_eq!(request(&mut stream, 0), b"");
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 70000\r\n\r\n")
            .unwrap();
        stream.write_all(&reply).unwrap();
    });
    let body = http(address, WAIT, 70_000).exchange(b"").unwrap();
    assert_eq!(body.len(), 70_000);
    assert_eq!(body, expected);
    server.join().unwrap();
}

#[test]
fn preserves_reply_line_endings() {
    for body in [b"end\n".as_slice(), b"end\r\n"] {
        let (address, server) = serve(move |mut stream| {
            assert_eq!(request(&mut stream, 0), b"");
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
        });
        assert_eq!(http(address, WAIT, 5).exchange(b"").unwrap(), body);
        server.join().unwrap();
    }
}

fn refuse_reply(reply: &'static [u8], kind: io::ErrorKind) {
    let (address, server) = serve(move |mut stream| {
        assert_eq!(request(&mut stream, 0), b"");
        stream.write_all(reply).unwrap();
    });
    assert_eq!(
        http(address, WAIT, 5).exchange(b"").unwrap_err().kind(),
        kind
    );
    server.join().unwrap();
}

#[test]
fn refuses_status_500() {
    refuse_reply(
        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 4\r\n\r\noops",
        io::ErrorKind::InvalidData,
    );
}

#[test]
fn refuses_other_success_statuses() {
    for reply in [
        b"HTTP/1.1 201 Created\r\nContent-Length: 1\r\n\r\nx".as_slice(),
        b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 206 Partial Content\r\nContent-Length: 1\r\n\r\nx",
    ] {
        refuse_reply(reply, io::ErrorKind::InvalidData);
    }
}

#[test]
fn refuses_missing_length() {
    refuse_reply(
        b"HTTP/1.1 200 OK\r\nDate: today\r\n\r\n",
        io::ErrorKind::InvalidData,
    );
}

#[test]
fn refuses_unreadable_or_ambiguous_framing() {
    for reply in [
        b"HTTP/1.1 200 OK\r\nContent-Length: +1\r\n\r\nx".as_slice(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\nx",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 1\r\n\r\nx",
    ] {
        refuse_reply(reply, io::ErrorKind::InvalidData);
    }
}

#[test]
fn refuses_malformed_header_lines() {
    for reply in [
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n X: folded\r\n\r\nx".as_slice(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\tX: folded\r\n\r\nx",
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n folded\r\n\r\nx",
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length : 2\r\n\r\nx",
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nTransfer-Encoding\t: chunked\r\n\r\nx",
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nMissing-Colon\r\n\r\nx",
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n: empty\r\n\r\nx",
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nBad(Name): value\r\n\r\nx",
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nX: first\nsecond\r\n\r\nx",
    ] {
        refuse_reply(reply, io::ErrorKind::InvalidData);
    }
}

#[test]
fn refuses_length_over_limit_before_reading_body() {
    let (address, server) = serve(|mut stream| {
        assert_eq!(request(&mut stream, 0), b"");
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\n")
            .unwrap();
        // Withhold the body until the client closes or its own deadline expires.
        assert_eq!(stream.read(&mut [0]).unwrap(), 0);
    });
    assert_eq!(
        http(address, Duration::from_millis(50), 5)
            .exchange(b"")
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    server.join().unwrap();
}

#[test]
fn refuses_short_body() {
    refuse_reply(
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nfour",
        io::ErrorKind::UnexpectedEof,
    );
}

#[test]
fn refuses_silent_server() {
    let (address, server) = serve(|mut stream| {
        assert_eq!(request(&mut stream, 0), b"");
        stream.set_read_timeout(Some(WAIT)).unwrap();
        match stream.read(&mut [0]) {
            Ok(0) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                // A caller using the longer write budget will receive this reply.
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                    .unwrap();
            }
            result => panic!("expected the caller to close: {result:?}"),
        }
    });
    let mut http = Http::new(
        address,
        "/mail",
        WAIT,
        SERVER_WAIT,
        Duration::from_millis(50),
        5,
    );
    assert_eq!(
        http.exchange(b"").unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    server.join().unwrap();
}

#[test]
fn rejects_invalid_origin_form_before_connecting() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    for path in [
        "",
        "mail",
        "/x#fragment",
        "/x y",
        "/x[",
        "/é",
        "/%",
        "/%a",
        "/%zz",
    ] {
        let mut http = Http::new(address, path, WAIT, WAIT, Duration::ZERO, 0);
        assert_eq!(
            http.exchange(b"").unwrap_err().kind(),
            io::ErrorKind::InvalidInput,
            "{path:?}"
        );
    }
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn sends_origin_form_with_escaped_path_and_query() {
    const PATH: &str = "/a%2fb/~name!$&'()*+,;=:@-._?q=/%3f?";
    let (address, server) = serve(|mut stream| {
        let address = stream.local_addr().unwrap();
        let expected = format!(
            "POST {PATH} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/octet-stream\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let mut headers = vec![0; expected.len()];
        stream.read_exact(&mut headers).unwrap();
        assert_eq!(headers, expected.as_bytes());
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nX-Token_~: ok\r\n\r\n")
            .unwrap();
    });
    let mut http = Http::new(address, PATH, WAIT, WAIT, WAIT, 0);
    assert_eq!(http.exchange(b"").unwrap(), b"");
    server.join().unwrap();
}

#[test]
fn refuses_closed_port() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    assert_eq!(
        http(address, WAIT, 5).exchange(b"").unwrap_err().kind(),
        io::ErrorKind::ConnectionRefused
    );
}

#[test]
fn accepts_headers_split_across_writes() {
    let (address, server) = serve(|mut stream| {
        assert_eq!(request(&mut stream, 4), b"poll");
        stream.set_nodelay(true).unwrap();
        for part in [
            b"HTTP/1.1 20".as_slice(),
            b"0 OK\r",
            b"\ncontent-len",
            b"gth:\t5\r\n\r",
            b"\nthree",
        ] {
            stream.write_all(part).unwrap();
        }
    });
    assert_eq!(http(address, WAIT, 5).exchange(b"poll").unwrap(), b"three");
    server.join().unwrap();
}

#[test]
fn refuses_headers_over_bound() {
    let (address, server) = serve(|mut stream| {
        assert_eq!(request(&mut stream, 0), b"");
        let reply = format!(
            "HTTP/1.1 200 OK\r\nX-Large: {}\r\nContent-Length: 0\r\n\r\n",
            "a".repeat(8 * 1024)
        );
        stream.write_all(reply.as_bytes()).unwrap();
    });
    assert_eq!(
        http(address, WAIT, 0).exchange(b"").unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    server.join().unwrap();
}
