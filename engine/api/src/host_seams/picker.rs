//! The file picker's runner half (LLP 1069.002): the element a
//! `showPicker(id)` names, the hold an agent answers in its place (LLP
//! 1069.007 D3, D4), the `app:/tmp/picked/` names a host copies into, and
//! the `change` payload a host reports. The runner never sees the bytes.
//!
//! The payload (host event kind 26) is one line per file, tab-separated:
//! `path`, `name`, `type`, `size`, `width`, `height`, `duration`, the last
//! three empty when unread. A host writes names with tabs and newlines as
//! spaces.

pub mod shared;
use exact_plan::Value;
use exact_scene_schema::dom::ViewId;

/// One picked file, as `change` delivers it (the `Picked` shape).
#[derive(Debug, Clone, PartialEq)]
pub struct Picked {
    /// `app:/tmp/picked/<id>.<ext>`.
    pub path: String,
    /// The original name, for display.
    pub name: String,
    /// The MIME type of what is at `path`.
    pub mime: String,
    /// Bytes at `path`.
    pub size: f64,
    /// Pixels, orientation applied, when read.
    pub width: Option<f64>,
    /// Pixels, orientation applied, when read.
    pub height: Option<f64>,
    /// A video's seconds, when read.
    pub duration: Option<f64>,
}

impl Picked {
    /// The record, in the `Picked` shape's field order.
    pub fn value(&self) -> Value {
        let maybe = |n: Option<f64>| n.map_or(Value::NONE, |n| Value::some(Value::Number(n)));
        Value::record(vec![
            Value::str(&self.path),
            Value::str(&self.name),
            Value::str(&self.mime),
            Value::Number(self.size),
            maybe(self.width),
            maybe(self.height),
            maybe(self.duration),
        ])
    }

    /// Decode a host's payload; `None` for anything malformed, or a path
    /// outside `app:/tmp/picked/`.
    pub fn payload(payload: &str) -> Option<Vec<Picked>> {
        Self::payload_under(payload, PICKED)
    }

    /// [`Picked::payload`] for files under `dir` (`app:/tmp/shared/` for a
    /// share's, LLP 1133.024 D3).
    pub fn payload_under(payload: &str, dir: &str) -> Option<Vec<Picked>> {
        let number = |s: &str| {
            let n = exact_num::parse_f64(s).ok()?;
            (n.is_finite() && n >= 0.0).then_some(n)
        };
        let maybe = |s: &str| {
            if s.is_empty() {
                Some(None)
            } else {
                number(s).map(Some)
            }
        };
        let mut out = Vec::new();
        for line in payload.lines().filter(|l| !l.is_empty()) {
            let f: Vec<&str> = line.split('\t').collect();
            let [path, name, mime, size, width, height, duration] = f[..] else {
                return None;
            };
            let rest = path.strip_prefix(dir)?;
            if rest.is_empty() || rest.contains('/') || rest.contains("..") {
                return None;
            }
            out.push(Picked {
                path: path.into(),
                name: name.into(),
                mime: mime.into(),
                size: number(size)?,
                width: maybe(width)?,
                height: maybe(height)?,
                duration: maybe(duration)?,
            });
        }
        Some(out)
    }

    /// The payload line a host writes for this file.
    pub fn line(&self) -> String {
        let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        let maybe = |n: Option<f64>| n.map(|n| n.to_string()).unwrap_or_default();
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.path,
            clean(&self.name),
            clean(&self.mime),
            self.size,
            maybe(self.width),
            maybe(self.height),
            maybe(self.duration)
        )
    }
}

/// Where every picked file lands.
pub const PICKED: &str = "app:/tmp/picked/";

/// What a `showPicker(id)` names: the file input and what it asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct PickerRequest {
    /// The input's view.
    pub view: ViewId,
    /// `accept`'s tokens, as HTML reads them (trimmed, lowercased).
    pub accept: Vec<String>,
    /// `multiple`.
    pub multiple: bool,
}

impl PickerRequest {
    /// `{"view":…,"accept":[…],"multiple":…}`: what a host presents from,
    /// and, less the view, the hold's inspection summary (LLP 1069.007 D3).
    pub fn json(&self, id: &str, with_view: bool) -> String {
        let mut s = String::from("{");
        if with_view {
            s.push_str(&format!("\"view\":{},", self.view));
        }
        s.push_str("\"id\":");
        super::json_fmt::quote(id, &mut s);
        s.push_str(",\"accept\":[");
        for (i, t) in self.accept.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            super::json_fmt::quote(t, &mut s);
        }
        s.push_str(&format!("],\"multiple\":{}}}", self.multiple));
        s
    }
}

/// An extension for a picked file's name: the original's, when it is short
/// and plain, else `bin`.
pub fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| !e.is_empty() && e.len() <= 8 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
        .unwrap_or_else(|| "bin".into())
}

/// The MIME type a file's name says, as a browser guesses it; unknown is
/// `application/octet-stream`.
pub fn mime_for(name: &str) -> &'static str {
    let ext = extension(name);
    MIME_TYPES
        .iter()
        .find(|(e, _)| *e == ext)
        .map_or("application/octet-stream", |(_, m)| m)
}

/// Keep a matching name extension; otherwise use the delivered MIME's extension.
pub fn extension_for(name: &str, mime: &str) -> String {
    if mime_for(name) == mime {
        return extension(name);
    }
    MIME_TYPES
        .iter()
        .find(|(_, m)| *m == mime)
        .map_or_else(|| extension(name), |(e, _)| (*e).into())
}

const MIME_TYPES: &[(&str, &str)] = &[
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("png", "image/png"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("heic", "image/heic"),
    ("heif", "image/heif"),
    ("avif", "image/avif"),
    ("tif", "image/tiff"),
    ("tiff", "image/tiff"),
    ("svg", "image/svg+xml"),
    ("bmp", "image/bmp"),
    ("ico", "image/vnd.microsoft.icon"),
    ("mp4", "video/mp4"),
    ("mov", "video/quicktime"),
    ("m4v", "video/x-m4v"),
    ("webm", "video/webm"),
    ("mp3", "audio/mpeg"),
    ("wav", "audio/wav"),
    ("m4a", "audio/mp4"),
    ("ogg", "audio/ogg"),
    ("pdf", "application/pdf"),
    ("json", "application/json"),
    ("md", "text/markdown"),
    ("markdown", "text/markdown"),
    ("txt", "text/plain"),
    ("log", "text/plain"),
    ("csv", "text/csv"),
    ("tsv", "text/tab-separated-values"),
    ("html", "text/html"),
    ("htm", "text/html"),
    ("xhtml", "application/xhtml+xml"),
    ("css", "text/css"),
    ("xml", "application/xml"),
    ("yaml", "application/yaml"),
    ("yml", "application/yaml"),
];

/// Whether `accept` takes a file named `name` of type `mime`, as HTML
/// matches it: absent or `*/*` accepts all; otherwise an extension,
/// `kind/*`, or the exact type.
pub fn accepts(accept: &[String], name: &str, mime: &str) -> bool {
    if accept.is_empty() || accept.iter().any(|t| t == "*/*") {
        return true;
    }
    let ext = format!(".{}", extension(name));
    accept.iter().any(|t| {
        t == &ext
            || (t.starts_with('.')
                && mime_for(t) != "application/octet-stream"
                && mime_for(t) == mime
                && (!name
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(name)
                    .contains('.')
                    || mime_for(name) == mime))
            || t == mime
            || t.strip_suffix("/*")
                .is_some_and(|kind| mime.split('/').next() == Some(kind))
    })
}

/// iOS Safari's rule, on every host (LLP 1069.002 D6): a HEIC or HEIF
/// photo is delivered as JPEG when `accept` names images but not HEIC;
/// otherwise as it is.
pub fn delivered_type<'a>(mime: &'a str, accept: &[String]) -> &'a str {
    let heic = matches!(mime, "image/heic" | "image/heif");
    let keeps = accept.iter().any(|t| {
        matches!(
            t.as_str(),
            "*/*" | "image/*" | "image/heic" | "image/heif" | ".heic" | ".heif"
        )
    });
    let images = accept.iter().any(|t| t.starts_with("image/"));
    if heic && !keeps && images {
        "image/jpeg"
    } else {
        mime
    }
}

/// The paths in a `type @t` answer to a picker: one per line (the driver
/// writes absolute paths), or, on one line, separated by spaces.
pub fn answer_paths(value: &str) -> Vec<String> {
    let lines: Vec<&str> = value
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if !value.contains('\n') {
        return value.split_whitespace().map(str::to_owned).collect();
    }
    lines.into_iter().map(str::to_owned).collect()
}
