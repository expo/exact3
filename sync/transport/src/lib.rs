//! The development carriage for opaque sync bytes sends `POST <path> HTTP/1.1`
//! with Host, Content-Type: application/octet-stream, Content-Length, and
//! Connection: close. The request body is exactly the supplied bytes.
//!
//! A reply must have status 200, a header block of at most 8 KiB, and a readable
//! Content-Length within the caller's bound. The body is that many bytes. An
//! incomplete reply, invalid framing, or expired time limit returns an error
//! without any reply bytes. Each call opens one plain TCP connection. TLS,
//! redirects, chunked bodies, connection reuse, and retries are unsupported.

#![forbid(unsafe_code)]

mod sender;

pub use sender::Sender;

use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    thread,
    time::{Duration, Instant},
};

const MAX_HEADERS: usize = 8 * 1024;
const WRITE_CHUNK: usize = 64 * 1024;

/// One exchange with a server: a request's bytes out, the reply's bytes back.
/// An error gives the caller no reply bytes and conveys no outcome at the server.
/// The caller may ask its door for request bytes again later.
pub trait Exchange {
    type Error;

    fn exchange(&mut self, request: &[u8]) -> Result<Vec<u8>, Self::Error>;
}

/// The development carriage: one HTTP/1.1 POST a call, over a plain TCP connection.
pub struct Http {
    authority: SocketAddr,
    path: String,
    connect_timeout: Duration,
    write_timeout: Duration,
    read_timeout: Duration,
    max_reply: usize,
}

impl Http {
    /// Create a carriage for a numeric authority and an origin-form path.
    /// Each timeout bounds its entire phase: connect, send, or receive.
    pub fn new(
        authority: SocketAddr,
        path: impl Into<String>,
        connect_timeout: Duration,
        write_timeout: Duration,
        read_timeout: Duration,
        max_reply: usize,
    ) -> Self {
        Self {
            authority,
            path: path.into(),
            connect_timeout,
            write_timeout,
            read_timeout,
            max_reply,
        }
    }

    fn request_headers(&self, length: usize) -> String {
        let host = SocketAddr::new(self.authority.ip(), self.authority.port());
        format!(
            "POST {} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/octet-stream\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n",
            self.path
        )
    }
}

impl Exchange for Http {
    type Error = io::Error;

    fn exchange(&mut self, request: &[u8]) -> io::Result<Vec<u8>> {
        if !origin_form(&self.path) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid HTTP path",
            ));
        }

        let mut socket = TcpStream::connect_timeout(&self.authority, self.connect_timeout)?;
        let headers = self.request_headers(request.len());
        socket.set_nonblocking(true)?;
        let write_started = Instant::now();
        for mut bytes in [headers.as_bytes(), request] {
            while !bytes.is_empty() {
                time_left(write_started, self.write_timeout)?;
                let chunk = &bytes[..bytes.len().min(WRITE_CHUNK)];
                match socket.write(chunk) {
                    Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                    Ok(count) => bytes = &bytes[count..],
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        // A blocked peer adds at most a 1 ms pause beyond the limit,
                        // apart from scheduling and one bounded nonblocking write.
                        let left = time_left(write_started, self.write_timeout)?;
                        thread::sleep(left.min(Duration::from_millis(1)));
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        time_left(write_started, self.write_timeout)?;
        socket.set_nonblocking(false)?;

        let mut reader = Reply {
            socket,
            started: Instant::now(),
            timeout: self.read_timeout,
        };
        let headers = read_headers(&mut reader)?;
        let length = reply_length(&headers)?;
        if length > self.max_reply {
            return Err(invalid("reply Content-Length exceeds the caller's limit"));
        }
        let mut body = Vec::new();
        // With a bounded reader, allocation follows the bytes that actually arrive.
        (&mut reader).take(length as u64).read_to_end(&mut body)?;
        if body.len() != length {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        time_left(reader.started, reader.timeout)?;
        Ok(body)
    }
}

fn origin_form(path: &str) -> bool {
    let Some(mut bytes) = path.as_bytes().strip_prefix(b"/") else {
        return false;
    };
    while let Some((&byte, tail)) = bytes.split_first() {
        bytes = match byte {
            b'%' => match tail {
                [high, low, rest @ ..] if high.is_ascii_hexdigit() && low.is_ascii_hexdigit() => {
                    rest
                }
                _ => return false,
            },
            // The first '?' starts the query, which also allows '/' and '?'.
            byte if byte.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/?".contains(&byte) => tail,
            _ => return false,
        };
    }
    true
}

struct Reply {
    socket: TcpStream,
    started: Instant,
    timeout: Duration,
}

impl Read for Reply {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.socket
            .set_read_timeout(Some(time_left(self.started, self.timeout)?))?;
        self.socket.read(bytes).map_err(socket_error)
    }
}

fn time_left(started: Instant, limit: Duration) -> io::Result<Duration> {
    match limit.checked_sub(started.elapsed()) {
        Some(left) if !left.is_zero() => Ok(left),
        _ => Err(io::ErrorKind::TimedOut.into()),
    }
}

fn socket_error(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::WouldBlock {
        io::ErrorKind::TimedOut.into()
    } else {
        error
    }
}

fn read_headers(reader: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut headers = Vec::new();
    let mut byte = [0];
    // Read just the header so a rejected length never consumes body bytes.
    while headers.len() < MAX_HEADERS {
        reader.read_exact(&mut byte)?;
        headers.push(byte[0]);
        if headers.ends_with(b"\r\n\r\n") {
            return Ok(headers);
        }
    }
    Err(invalid("reply headers exceed 8 KiB"))
}

fn reply_length(headers: &[u8]) -> io::Result<usize> {
    let headers = std::str::from_utf8(&headers[..headers.len() - 4])
        .map_err(|_| invalid("unreadable reply headers"))?;
    let mut lines = headers.split("\r\n");
    let mut status = lines.next().unwrap_or_default().splitn(3, ' ');
    if !matches!(status.next(), Some("HTTP/1.1" | "HTTP/1.0")) || status.next() != Some("200") {
        return Err(invalid("expected HTTP status 200"));
    }
    let mut length = None;
    for line in lines {
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| invalid("unreadable reply header"))?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^`_|~".contains(&byte))
            || value
                .bytes()
                .any(|byte| byte.is_ascii_control() && byte != b'\t')
        {
            return Err(invalid("unreadable reply header"));
        }
        if name.eq_ignore_ascii_case("Transfer-Encoding") {
            return Err(invalid("reply uses Transfer-Encoding"));
        }
        if name.eq_ignore_ascii_case("Content-Length") {
            let value = value.trim_matches([' ', '\t']);
            if length.is_some() || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(invalid("unreadable reply Content-Length"));
            }
            length = Some(
                value
                    .parse()
                    .map_err(|_| invalid("unreadable reply Content-Length"))?,
            );
        }
    }
    length.ok_or_else(|| invalid("missing reply Content-Length"))
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv6Addr, SocketAddrV6};

    #[test]
    fn host_omits_the_ipv6_zone() {
        let scoped = SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::LOCALHOST, 8080, 0, 7));
        let http = Http::new(
            scoped,
            "/",
            Duration::ZERO,
            Duration::ZERO,
            Duration::ZERO,
            0,
        );
        assert_eq!(
            http.request_headers(0).lines().nth(1),
            Some("Host: [::1]:8080")
        );
    }
}
