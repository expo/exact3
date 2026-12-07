use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const LIMIT: usize = 16 * 1024;
const FORM: &str = "application/x-www-form-urlencoded";

pub struct Request {
    pub method: String,
    pub target: String,
    pub bearer: Option<String>,
    pub form: Option<Vec<u8>>,
}

pub enum Response {
    Content(&'static str, &'static str, String),
    Redirect(String),
}

impl Response {
    pub fn json(status: &'static str, value: impl serde::Serialize) -> Self {
        let body = serde_json::to_string(&value).expect("fixture JSON");
        Self::Content(status, "application/json", body)
    }

    /// The status code answered.
    pub fn code(&self) -> u16 {
        match self {
            Self::Content(status, ..) => status[..3].parse().unwrap_or(0),
            Self::Redirect(_) => 302,
        }
    }
}

fn read_request(stream: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut head = Vec::new();
    let mut limited = reader.by_ref().take(LIMIT as u64);
    while !head.ends_with(b"\r\n\r\n") {
        if limited.read_until(b'\n', &mut head).ok()? == 0 {
            return None;
        }
    }
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut request = httparse::Request::new(&mut headers);
    if request.parse(&head).ok()?.is_partial() {
        return None;
    }
    let header = |name| {
        request
            .headers
            .iter()
            .filter(move |h| h.name.eq_ignore_ascii_case(name))
    };
    let mut lengths = header("content-length");
    let length = match lengths.next() {
        Some(item) => std::str::from_utf8(item.value).ok()?.trim().parse().ok()?,
        None => 0,
    };
    if length > LIMIT || lengths.next().is_some() || header("transfer-encoding").next().is_some() {
        return None;
    }
    let value = |name| std::str::from_utf8(header(name).next()?.value).ok();
    let form = value("content-type").and_then(|value| value.split(';').next());
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some(Request {
        method: request.method?.into(),
        target: request.path?.into(),
        bearer: value("authorization")
            .and_then(|value| value.strip_prefix("Bearer "))
            .map(str::to_owned),
        form: form
            .filter(|kind| kind.trim().eq_ignore_ascii_case(FORM))
            .map(|_| body),
    })
}

/// Read one request from `stream`: `None` when the stream cannot be given its timeouts, and
/// `Some(None)` when what arrived is not a request the fixture reads.
pub fn read(stream: &TcpStream) -> Option<Option<Request>> {
    let timeout = Some(Duration::from_secs(2));
    if stream.set_read_timeout(timeout).is_err() || stream.set_write_timeout(timeout).is_err() {
        return None;
    }
    Some(read_request(stream))
}

pub fn bad_request() -> Response {
    Response::json(
        "400 Bad Request",
        serde_json::json!({"error":"invalid_request"}),
    )
}

pub fn write(mut stream: TcpStream, response: Response) {
    let (status, header, body) = match response {
        Response::Content(status, kind, body) => (status, format!("Content-Type: {kind}"), body),
        Response::Redirect(url) => ("302 Found", format!("Location: {url}"), String::new()),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nConnection: close\r\nCache-Control: no-store\r\nContent-Length: {}\r\n{header}\r\n\r\n{body}",
        body.len(),
    );
}
