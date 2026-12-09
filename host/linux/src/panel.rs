//! What an app asks of the Flipper One's system interface (LLP 1231 D8). The interface
//! hosts each app as a Wayland client and listens on the socket it names in
//! `FLIPCTL_SOCKET`, for requests in HTTP's form. An app started outside it has no such
//! socket, and there is nothing to ask.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

/// The interface's socket, for an app the interface hosts.
pub fn socket() -> Result<PathBuf, String> {
    let named = std::env::var_os("FLIPCTL_SOCKET").map(PathBuf::from);
    named.ok_or_else(|| {
        "FLIPCTL_SOCKET is not set: the app runs outside the system interface".to_string()
    })
}

/// Go to the background, as Back does once the app has no step left: the interface
/// shows the screen the app was opened from, and the app keeps running. The error says
/// why the interface did not take the request.
pub fn leave(socket: &Path) -> Result<(), String> {
    post(socket, "/leave").map(drop)
}

/// Put the interface's keyboard over the app, titled `title` and holding `text`, and
/// wait until the person puts it away: their text, or `None` if they cancelled. Only the
/// app in front can ask, and the keys are the keyboard's meanwhile.
pub fn type_text(socket: &Path, title: &str, text: &str) -> Result<Option<String>, String> {
    let path = format!("/keyboard?title={}&text={}", encoded(title), encoded(text));
    let body = post(socket, &path)?;
    let typed = string_field(&body, "text");
    typed.ok_or_else(|| format!("the system interface answered the keyboard with `{body}`"))
}

/// One POST, and the first line of the answer's body.
fn post(socket: &Path, path: &str) -> Result<String, String> {
    let refused = |e: std::io::Error| format!("the system interface did not take POST {path}: {e}");
    let mut stream = UnixStream::connect(socket).map_err(refused)?;
    let request = format!("POST {path} HTTP/1.1\r\nHost: flipctl\r\nContent-Length: 0\r\n\r\n");
    stream.write_all(request.as_bytes()).map_err(refused)?;
    let mut reader = BufReader::new(stream);
    let (mut status, mut header, mut body) = (String::new(), String::new(), String::new());
    reader.read_line(&mut status).map_err(refused)?;
    while reader.read_line(&mut header).map_err(refused)? > 0 && !header.trim_end().is_empty() {
        header.clear();
    }
    reader.read_line(&mut body).map_err(refused)?;
    match status.split(' ').nth(1) {
        Some("200") => Ok(body.trim_end().to_string()),
        _ => Err(format!(
            "the system interface answered POST {path} with `{}`",
            status.trim()
        )),
    }
}

/// A string field of the one-level JSON object the interface answers with: `Some(None)`
/// for `null`, and `None` if it is not there. The interface escapes only `\` and `"`.
pub fn string_field(body: &str, key: &str) -> Option<Option<String>> {
    let at = body.find(&format!("\"{key}\":"))? + key.len() + 3;
    let rest = body[at..].trim_start();
    if rest.starts_with("null") {
        return Some(None);
    }
    let mut characters = rest.strip_prefix('"')?.chars();
    let mut out = String::new();
    while let Some(character) = characters.next() {
        match character {
            '\\' => out.push(characters.next()?),
            '"' => return Some(Some(out)),
            character => out.push(character),
        }
    }
    None
}

/// A query value, percent-encoded but for the unreserved characters (RFC 3986, 2.3).
pub fn encoded(value: &str) -> String {
    let unreserved = |b: u8| b.is_ascii_alphanumeric() || b"-._~".contains(&b);
    let byte = |b: u8| match unreserved(b) {
        true => char::from(b).to_string(),
        false => format!("%{b:02X}"),
    };
    value.bytes().map(byte).collect()
}
