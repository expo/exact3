//! Zero-dependency HTTP/1.1 + persistent chunked `application/vnd.exact.x3rs+stream` client
//! for terminal SDUI apps (`LLP 1219.001`, `LLP 1222.001`).

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Maximum single HTTP response body admitted by the terminal client (2 MiB).
pub const MAX_HTTP_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Decoded HTTP/1.1 response from an SDUI server.
#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub content_type: String,
    pub push_epoch: u64,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

/// Optional resumable `X3RS` push cursor headers (`X-Exact-Push-Epoch`, `X-Exact-Skeleton-Id`,
/// `X-Exact-Last-Seq`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResumeHeaders {
    pub has_skeleton: bool,
    pub push_epoch: u64,
    pub skeleton_id: u64,
    pub last_seq: u64,
}

/// Parsed HTTP `host:port` authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SduiHttpClient {
    pub base_url: String,
    host: String,
    port: u16,
    timeout: Duration,
}

impl SduiHttpClient {
    /// Parse an `http://host[:port]` base URL (defaults to port `80`).
    pub fn new(base_url: &str) -> io::Result<Self> {
        let trimmed = base_url.trim().trim_end_matches('/');
        let rest = trimmed.strip_prefix("http://").ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "SduiHttpClient expects an http:// URL",
            )
        })?;
        let authority = rest.split('/').next().unwrap_or(rest);
        let (host, port) = if let Some(after_l) = authority.strip_prefix('[') {
            let (h, tail) = after_l.split_once(']').ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "unclosed IPv6 literal")
            })?;
            let p = if let Some(ps) = tail.strip_prefix(':') {
                ps.parse::<u16>().map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "invalid port number")
                })?
            } else {
                80
            };
            (h.to_owned(), p)
        } else if let Some((h, ps)) = authority.rsplit_once(':') {
            let p = ps
                .parse::<u16>()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid port number"))?;
            (h.to_owned(), p)
        } else {
            (authority.to_owned(), 80)
        };
        if host.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty host"));
        }
        Ok(Self {
            base_url: trimmed.to_owned(),
            host,
            port,
            timeout: Duration::from_secs(10),
        })
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    fn connect(&self) -> io::Result<TcpStream> {
        let addr = if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        };
        let stream = TcpStream::connect(addr)?;
        let _ = stream.set_read_timeout(Some(self.timeout));
        let _ = stream.set_write_timeout(Some(self.timeout));
        Ok(stream)
    }

    fn host_header(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// Perform an HTTP `GET` request with optional `Accept` and resumable push headers.
    pub fn get(
        &self,
        path: &str,
        accept: Option<&str>,
        resume: Option<ResumeHeaders>,
    ) -> io::Result<HttpResponse> {
        self.request("GET", path, accept, resume, None)
    }

    /// Perform an HTTP `POST` request (e.g., FirstParty Server Action).
    pub fn post(
        &self,
        path: &str,
        accept: Option<&str>,
        resume: Option<ResumeHeaders>,
        body: Option<&[u8]>,
    ) -> io::Result<HttpResponse> {
        self.request("POST", path, accept, resume, body)
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        accept: Option<&str>,
        resume: Option<ResumeHeaders>,
        body: Option<&[u8]>,
    ) -> io::Result<HttpResponse> {
        let mut stream = self.connect()?;
        let body_bytes = body.unwrap_or(&[]);
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n",
            self.host_header(),
            body_bytes.len()
        );
        if let Some(a) = accept {
            req.push_str(&format!("Accept: {a}\r\n"));
        }
        if let Some(r) = resume {
            append_resume_headers(&mut req, r);
        }
        req.push_str("\r\n");
        stream.write_all(req.as_bytes())?;
        if !body_bytes.is_empty() {
            stream.write_all(body_bytes)?;
        }
        stream.flush()?;

        let mut reader = BufReader::new(stream);
        let (status, headers) = read_response_head(&mut reader)?;
        let content_type = headers.get("content-type").cloned().unwrap_or_default();
        let push_epoch = headers
            .get("x-exact-push-epoch")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);

        let is_chunked = headers
            .get("transfer-encoding")
            .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
        let mut resp_body = Vec::new();
        if is_chunked {
            while let Some(chunk) = read_next_chunk(&mut reader)? {
                if resp_body.len() + chunk.len() > MAX_HTTP_BODY_BYTES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "HTTP chunked body exceeded limit",
                    ));
                }
                resp_body.extend_from_slice(&chunk);
            }
        } else if let Some(len) = headers
            .get("content-length")
            .and_then(|s| s.parse::<usize>().ok())
        {
            if len > MAX_HTTP_BODY_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "HTTP Content-Length exceeded limit",
                ));
            }
            resp_body.resize(len, 0);
            reader.read_exact(&mut resp_body)?;
        } else {
            let mut limited = reader.take((MAX_HTTP_BODY_BYTES + 1) as u64);
            limited.read_to_end(&mut resp_body)?;
            if resp_body.len() > MAX_HTTP_BODY_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "HTTP body exceeded limit",
                ));
            }
        }

        Ok(HttpResponse {
            status,
            content_type,
            push_epoch,
            headers,
            body: resp_body,
        })
    }

    /// Open a background persistent chunked `application/vnd.exact.x3rs+stream` subscription.
    pub fn subscribe_push(
        &self,
        path: String,
        stream_id: u64,
        resume: ResumeHeaders,
    ) -> PushStreamSubscription {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let client = self.clone();

        let join = thread::spawn(move || {
            let addr = if client.host.contains(':') {
                format!("[{}]:{}", client.host, client.port)
            } else {
                format!("{}:{}", client.host, client.port)
            };
            let mut stream = match TcpStream::connect(addr) {
                Ok(s) => s,
                Err(e) => {
                    let _ = tx.send(PushEvent::Disconnected {
                        stream_id,
                        reason: format!("connect failed: {e}"),
                    });
                    return;
                }
            };
            let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
            let mut req = format!(
                "GET {path} HTTP/1.1\r\nHost: {}\r\nAccept: application/vnd.exact.x3rs+stream\r\nConnection: keep-alive\r\n",
                client.host_header()
            );
            append_resume_headers(&mut req, resume);
            req.push_str("\r\n");
            if stream.write_all(req.as_bytes()).is_err() || stream.flush().is_err() {
                let _ = tx.send(PushEvent::Disconnected {
                    stream_id,
                    reason: "write request failed".into(),
                });
                return;
            }

            let mut reader = BufReader::new(stream);
            let (status, headers) = match read_response_head_polling(&mut reader, &stop_bg) {
                Ok(v) => v,
                Err(e) => {
                    if !stop_bg.load(Ordering::SeqCst) {
                        let _ = tx.send(PushEvent::Disconnected {
                            stream_id,
                            reason: format!("head failed: {e}"),
                        });
                    }
                    return;
                }
            };
            if status != 200 {
                let _ = tx.send(PushEvent::Disconnected {
                    stream_id,
                    reason: format!("HTTP {status}"),
                });
                return;
            }
            let epoch = headers
                .get("x-exact-push-epoch")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            if tx.send(PushEvent::Connected { stream_id, epoch }).is_err() {
                return;
            }

            let is_chunked = headers
                .get("transfer-encoding")
                .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
            if is_chunked {
                loop {
                    if stop_bg.load(Ordering::SeqCst) {
                        break;
                    }
                    match read_next_chunk_polling(&mut reader, &stop_bg) {
                        Ok(Some(bytes)) => {
                            if tx.send(PushEvent::Chunk { stream_id, bytes }).is_err() {
                                break;
                            }
                        }
                        Ok(None) => {
                            let _ = tx.send(PushEvent::Disconnected {
                                stream_id,
                                reason: "stream closed".into(),
                            });
                            break;
                        }
                        Err(e) => {
                            if !stop_bg.load(Ordering::SeqCst) {
                                let _ = tx.send(PushEvent::Disconnected {
                                    stream_id,
                                    reason: format!("read error: {e}"),
                                });
                            }
                            break;
                        }
                    }
                }
            } else {
                let mut buf = [0u8; 8192];
                loop {
                    if stop_bg.load(Ordering::SeqCst) {
                        break;
                    }
                    match reader.read(&mut buf) {
                        Ok(0) => {
                            let _ = tx.send(PushEvent::Disconnected {
                                stream_id,
                                reason: "EOF".into(),
                            });
                            break;
                        }
                        Ok(n) => {
                            if tx
                                .send(PushEvent::Chunk {
                                    stream_id,
                                    bytes: buf[..n].to_vec(),
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                            ) =>
                        {
                            continue;
                        }
                        Err(e) => {
                            let _ = tx.send(PushEvent::Disconnected {
                                stream_id,
                                reason: format!("read error: {e}"),
                            });
                            break;
                        }
                    }
                }
            }
        });

        PushStreamSubscription {
            rx,
            stop,
            join: Some(join),
        }
    }
}

/// Event emitted by a background [`PushStreamSubscription`].
#[derive(Clone, Debug)]
pub enum PushEvent {
    Connected { stream_id: u64, epoch: u64 },
    Chunk { stream_id: u64, bytes: Vec<u8> },
    Disconnected { stream_id: u64, reason: String },
}

/// Active background persistent `X3RS` push stream subscription (cancels cleanly on drop).
pub struct PushStreamSubscription {
    rx: Receiver<PushEvent>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl PushStreamSubscription {
    /// Non-blocking drain of all arrived push events.
    pub fn drain_events(&self) -> Vec<PushEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
        out
    }

    /// Signal the background reader thread to stop.
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for PushStreamSubscription {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn append_resume_headers(req: &mut String, r: ResumeHeaders) {
    if r.has_skeleton && r.push_epoch != 0 {
        req.push_str(&format!("X-Exact-Push-Epoch: {}\r\n", r.push_epoch));
        req.push_str(&format!("X-Exact-Skeleton-Id: {}\r\n", r.skeleton_id));
        req.push_str(&format!("X-Exact-Last-Seq: {}\r\n", r.last_seq));
    }
}

fn read_response_head<R: BufRead>(reader: &mut R) -> io::Result<(u16, BTreeMap<String, String>)> {
    let mut status_line = String::new();
    if reader.read_line(&mut status_line)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "empty HTTP response",
        ));
    }
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad HTTP status line"))?;
    let mut headers = BTreeMap::new();
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    Ok((status, headers))
}

fn read_line_polling<R: BufRead>(
    reader: &mut R,
    stop: &AtomicBool,
    out: &mut String,
) -> io::Result<usize> {
    out.clear();
    loop {
        if stop.load(Ordering::SeqCst) {
            return Ok(0);
        }
        match reader.read_line(out) {
            Ok(n) => return Ok(n),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if out.ends_with('\n') {
                    return Ok(out.len());
                }
                continue;
            }
            Err(e) => return Err(e),
        }
    }
}

fn read_exact_polling<R: Read>(
    reader: &mut R,
    stop: &AtomicBool,
    buf: &mut [u8],
) -> io::Result<()> {
    let mut pos = 0usize;
    while pos < buf.len() {
        if stop.load(Ordering::SeqCst) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
        match reader.read(&mut buf[pos..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated HTTP chunk",
                ));
            }
            Ok(n) => pos += n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn read_response_head_polling<R: BufRead>(
    reader: &mut R,
    stop: &AtomicBool,
) -> io::Result<(u16, BTreeMap<String, String>)> {
    let mut status_line = String::new();
    if read_line_polling(reader, stop, &mut status_line)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "empty HTTP response",
        ));
    }
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad HTTP status line"))?;
    let mut headers = BTreeMap::new();
    let mut line = String::new();
    loop {
        if read_line_polling(reader, stop, &mut line)? == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    Ok((status, headers))
}

fn read_next_chunk<R: BufRead>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut size_line = String::new();
    if reader.read_line(&mut size_line)? == 0 {
        return Ok(None);
    }
    let hex = size_line.trim().split(';').next().unwrap_or("").trim();
    let size = usize::from_str_radix(hex, 16)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad chunk size"))?;
    if size == 0 {
        let mut trailer = String::new();
        let _ = reader.read_line(&mut trailer);
        return Ok(None);
    }
    if size > MAX_HTTP_BODY_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "chunk exceeds limit",
        ));
    }
    let mut data = vec![0u8; size];
    reader.read_exact(&mut data)?;
    let mut crlf = [0u8; 2];
    reader.read_exact(&mut crlf)?;
    Ok(Some(data))
}

fn read_next_chunk_polling<R: BufRead>(
    reader: &mut R,
    stop: &AtomicBool,
) -> io::Result<Option<Vec<u8>>> {
    let mut size_line = String::new();
    if read_line_polling(reader, stop, &mut size_line)? == 0 {
        return Ok(None);
    }
    let hex = size_line.trim().split(';').next().unwrap_or("").trim();
    if hex.is_empty() {
        return Ok(None);
    }
    let size = usize::from_str_radix(hex, 16)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad chunk size"))?;
    if size == 0 {
        let mut trailer = String::new();
        let _ = read_line_polling(reader, stop, &mut trailer);
        return Ok(None);
    }
    if size > MAX_HTTP_BODY_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "chunk exceeds limit",
        ));
    }
    let mut data = vec![0u8; size];
    read_exact_polling(reader, stop, &mut data)?;
    let mut crlf = [0u8; 2];
    read_exact_polling(reader, stop, &mut crlf)?;
    Ok(Some(data))
}
