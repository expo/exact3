use exact_sync_transport::{Exchange, Http};
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    thread,
    time::Duration,
};

const LIMIT: Duration = Duration::from_millis(250);

fn http(address: SocketAddr, read_limit: Duration, max_reply: usize) -> Http {
    Http::new(address, "/mail", LIMIT, LIMIT, read_limit, max_reply)
}

fn serve(handler: impl FnOnce(TcpStream) + Send + 'static) -> (SocketAddr, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let thread = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(LIMIT)).unwrap();
        stream.set_write_timeout(Some(LIMIT)).unwrap();
        handler(stream);
    });
    (address, thread)
}

fn request(stream: &mut TcpStream, length: usize) -> Vec<u8> {
    let address = stream.local_addr().unwrap();
    let expected = format!(
        "POST /mail HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/octet-stream\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
    );
    let mut headers = vec![0; expected.len()];
    stream.read_exact(&mut headers).unwrap();
    assert_eq!(headers, expected.as_bytes());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    body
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
        http(address, LIMIT, 5).exchange(b"\0in\xff").unwrap(),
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
    assert_eq!(http(address, LIMIT, 0).exchange(&payload).unwrap(), b"");
    server.join().unwrap();
}

fn refuse_reply(reply: &'static [u8], kind: io::ErrorKind) {
    let (address, server) = serve(move |mut stream| {
        assert_eq!(request(&mut stream, 0), b"");
        stream.write_all(reply).unwrap();
    });
    assert_eq!(
        http(address, LIMIT, 5).exchange(b"").unwrap_err().kind(),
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
fn refuses_silent_server_within_read_limit() {
    let (address, server) = serve(|mut stream| {
        assert_eq!(request(&mut stream, 0), b"");
        assert_eq!(stream.read(&mut [0]).unwrap(), 0);
    });
    let started = std::time::Instant::now();
    assert_eq!(
        http(address, Duration::from_millis(50), 5)
            .exchange(b"")
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );
    // Include connect, writes, and scheduler overhead around the 50 ms read limit.
    assert!(started.elapsed() < Duration::from_millis(100));
    server.join().unwrap();
}

#[test]
fn refuses_closed_port() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    assert_eq!(
        http(address, LIMIT, 5).exchange(b"").unwrap_err().kind(),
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
    assert_eq!(http(address, LIMIT, 5).exchange(b"poll").unwrap(), b"three");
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
        http(address, LIMIT, 0).exchange(b"").unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    server.join().unwrap();
}
