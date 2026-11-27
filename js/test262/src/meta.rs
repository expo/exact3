//! A test's metadata block, as the suite's `INTERPRETING.md` defines it.
use crate::Phase;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    pub includes: Vec<String>,
    pub flags: Vec<String>,
    pub features: Vec<String>,
    pub negative: Option<Negative>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Negative {
    pub phase: Phase,
    pub name: String,
}

impl Meta {
    pub fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }
}

/// Parse the block between `/*---` and `---*/`. Only the keys the runner
/// reads are kept; a malformed `negative` or a missing block is an error.
pub fn parse(source: &str) -> Result<Meta, String> {
    let start = source.find("/*---").ok_or("no metadata block")? + 5;
    let len = source[start..]
        .find("---*/")
        .ok_or("unterminated metadata block")?;
    let lines: Vec<&str> = source[start..start + len].lines().collect();
    let mut meta = Meta::default();
    let (mut phase, mut name) = (None, None);
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        at += 1;
        if line.starts_with([' ', '\t']) || line.trim().is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let list = match key {
            "includes" => &mut meta.includes,
            "flags" => &mut meta.flags,
            "features" => &mut meta.features,
            "negative" => {
                while at < lines.len() && lines[at].starts_with([' ', '\t']) {
                    if let Some((k, v)) = lines[at].trim().split_once(':') {
                        match k.trim() {
                            "phase" => phase = Some(v.trim().to_string()),
                            "type" => name = Some(v.trim().to_string()),
                            _ => {}
                        }
                    }
                    at += 1;
                }
                let phase = match phase.as_deref() {
                    Some("parse") => Phase::Parse,
                    Some("resolution") => Phase::Resolution,
                    Some("runtime") => Phase::Runtime,
                    other => return Err(format!("negative phase {other:?}")),
                };
                let name = name.take().ok_or("negative without a type")?;
                meta.negative = Some(Negative { phase, name });
                continue;
            }
            _ => continue,
        };
        if let Some(flow) = value.strip_prefix('[') {
            let mut text = flow.to_string();
            while !text.contains(']') && at < lines.len() {
                text.push(',');
                text.push_str(lines[at]);
                at += 1;
            }
            let inner = text.split(']').next().unwrap_or("");
            list.extend(inner.split(',').map(unquote).filter(|s| !s.is_empty()));
        } else if value.is_empty() {
            while at < lines.len() {
                match lines[at].trim().strip_prefix("- ") {
                    Some(item) => list.push(unquote(item)),
                    None if lines[at].trim().is_empty() => {}
                    None => break,
                }
                at += 1;
            }
        } else {
            list.push(unquote(value));
        }
    }
    Ok(meta)
}

fn unquote(s: &str) -> String {
    let s = s.split(" #").next().unwrap_or("").trim();
    s.trim_matches(|c| c == '"' || c == '\'').to_string()
}

/// True when `text` opens with a `use strict` directive, past comments.
pub fn opens_strict(text: &str) -> bool {
    let mut rest = text;
    loop {
        rest = rest.trim_start();
        if let Some(r) = rest.strip_prefix("//") {
            rest = r.split_once('\n').map_or("", |(_, r)| r);
        } else if let Some(r) = rest.strip_prefix("/*") {
            rest = r.split_once("*/").map_or("", |(_, r)| r);
        } else {
            return rest.starts_with("\"use strict\"") || rest.starts_with("'use strict'");
        }
    }
}
