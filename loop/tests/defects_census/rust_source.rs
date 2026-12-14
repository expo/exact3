use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct Source<'a> {
    pub ignored: BTreeSet<String>,
    pub modules: Vec<(String, &'a str, Option<&'a str>)>,
    pub includes: Vec<(String, bool, &'a str)>,
    pub launches: Vec<(String, Vec<&'a str>)>,
}

pub struct Scan {
    token: Regex,
    declaration: Regex,
    module_path: Regex,
    include: Regex,
    launch: Regex,
    fixture_launch: Regex,
    argument: Regex,
    noise: Regex,
    character: Regex,
}

impl Scan {
    pub fn new() -> Self {
        let bun = concat!(
            r#"Command::new\("bun"\)\s*"#,
            r#"\.args\(\s*\[\s*"test"\s*,((?:\s*"[.\w/-]+\.test\.mjs"\s*,)*\s*"[.\w/-]+\.test\.mjs"\s*,?\s*)\]\s*\)\s*"#,
        );
        Self {
            token: Regex::new(concat!(
                r"\bmod\s+\w+\s*[;{]|\binclude\s*!\s*\(",
                r"|#\s*\[\s*(?:ignore|test)\s*(?:\]|=)|[({\[)}\]]",
            ))
            .unwrap(),
            declaration: Regex::new(
                r"^\s*(?:\#\s*\[[^\]]*\]\s*)*(?:(?:pub(?:\([^)]*\))?|async|unsafe)\s+)*fn\s+(\w+)\b[^;{]*\{",
            )
            .unwrap(),
            module_path: Regex::new(concat!(
                r#"(?m)^[ \t]*#\[\s*path\s*=\s*"([^"\n\\]+)"\s*\][ \t]*\n"#,
                r"(?:[ \t]*(?:#\[[^\n]*\]|//[^\n]*|)[ \t]*\n)*[ \t]*",
                r"(?:pub(?:\([^)]*\))?[ \t]+)?(mod[ \t]+\w+[ \t]*;)",
            ))
            .unwrap(),
            include: Regex::new(concat!(
                r#"^include\s*!\s*\(\s*(?:"([.\w/-]+\.rs)"|"#,
                r#"concat!\(\s*env!\("CARGO_MANIFEST_DIR"\),\s*"/([.\w/-]+\.rs)"\s*,?\s*\))\s*\)\s*;"#,
            ))
            .unwrap(),
            launch: Regex::new(&format!(
                r"^\s*assert!\(std::process::{bun}\.current_dir\(generate::root\(\)\)\s*\.status\(\)\s*\.unwrap\(\)\s*\.success\(\)\s*\);",
            ))
            .unwrap(),
            // Only accept a direct launch after the temporary directory and fixture bindings.
            // A search anywhere in the body would also count an unused or conditional command.
            fixture_launch: Regex::new(&format!(
                concat!(
                    r"^\s*let \w+\s*=\s*tempfile::tempdir\(\)\.unwrap\(\);\s*",
                    r"let (?:\w+|\(\w+(?:,\s*\w+)+\))\s*=\s*\w+\(\w+\.path\(\)\);\s*",
                    r"let \w+\s*=\s*{}\.current_dir\(root_dir\(\)\)\s*",
                    r#"(?:\.env\("[A-Z_0-9]+",\s*(?:&\w+|"[\w,]+")\)\s*)+\.output\(\);"#,
                ),
                bun,
            ))
            .unwrap(),
            argument: Regex::new(r#""([^"]+)""#).unwrap(),
            noise: Regex::new(r#"//|/\*|\b(?:br|cr|r)#*"|"|'"#).unwrap(),
            character: Regex::new(r"^'(?:[^'\\\n]|\\(?:u\{[^}]*\}|x[0-9A-Fa-f]{2}|.))'").unwrap(),
        }
    }

    pub fn source<'a>(&self, path: &str, text: &'a str) -> Result<Source<'a>, String> {
        let code = self.mask(text);
        let mut result = Source::default();
        let paths: BTreeMap<_, _> = self
            .module_path
            .captures_iter(text)
            .map(|hit| (hit.get(2).unwrap().start(), hit.get(1).unwrap().as_str()))
            .collect();
        let has_launch = text.contains("Command::new(\"bun\")");
        let mut frames = Vec::new();
        let mut other = 0;
        for at in self.token.find_iter(&code) {
            let token = at.as_str();
            let scope = || frames.iter().flatten().copied().collect::<Vec<&str>>().join("::");
            let qualify = |name: &str| {
                let scope = scope();
                if scope.is_empty() {
                    name.to_owned()
                } else {
                    format!("{scope}::{name}")
                }
            };
            if token.starts_with("mod") {
                let name = text[at.start() + "mod".len()..at.end() - 1].trim();
                if token.ends_with('{') {
                    frames.push(Some(name));
                } else if other == 0 {
                    result.modules.push((scope(), name, paths.get(&at.start()).copied()));
                }
            } else if token.starts_with('#') {
                let ignored = token.contains("ignore");
                if other != 0 || !ignored && !has_launch {
                    if token.ends_with('=') {
                        frames.push(None);
                        other += 1;
                    }
                    continue;
                }
                // The ignore value is already masked. Read through the remaining attributes.
                let Some(end) = code[at.start()..].find(']').map(|end| at.start() + end + 1) else {
                    return Err(format!("{path}: unfinished Rust test attribute"));
                };
                if let Some(decl) = self.declaration.captures(&code[end..]) {
                    let name = qualify(decl.get(1).unwrap().as_str());
                    if ignored && !result.ignored.insert(name.clone()) {
                        return Err(format!("{path}#{name}: duplicate ignored Rust test name"));
                    }
                    if !ignored {
                        let body = &text[end + decl[0].len()..];
                        if let Some(launch) = self
                            .launch
                            .captures(body)
                            .or_else(|| self.fixture_launch.captures(body))
                        {
                            let args = launch.get(1).unwrap().as_str();
                            let files = self
                                .argument
                                .captures_iter(args)
                                .map(|arg| arg.get(1).unwrap().as_str())
                                .collect();
                            result.launches.push((name, files));
                        }
                    }
                } else if ignored {
                    return Err(format!("{path}: cannot name ignored Rust test"));
                }
                if token.ends_with('=') {
                    frames.push(None);
                    other += 1;
                }
            } else if token.starts_with("include") {
                if other == 0 {
                    if let Some(hit) = self.include.captures(&text[at.start()..]) {
                        let literal = hit.get(1);
                        let file = literal.or_else(|| hit.get(2)).unwrap().as_str();
                        result.includes.push((scope(), literal.is_none(), file));
                    }
                }
                frames.push(None);
                other += 1;
            } else if matches!(token, "(" | "[" | "{") {
                frames.push(None);
                other += 1;
            } else if let Some(frame) = frames.pop() {
                other -= usize::from(frame.is_none());
            }
        }
        Ok(result)
    }

    fn mask(&self, text: &str) -> String {
        let mut code = text.as_bytes().to_vec();
        let mut next = 0;
        while let Some(hit) = self.noise.find_at(text, next) {
            let tail = &text[hit.end()..];
            let end = match hit.as_str() {
                "//" => hit.end() + tail.find('\n').unwrap_or(tail.len()),
                "/*" => block_comment_end(text, hit.end()),
                "'" => self
                    .character
                    .find(&text[hit.start()..])
                    .map_or(hit.end(), |c| hit.start() + c.end()),
                "\"" => quoted_end(text, hit.end(), b'"').unwrap_or(text.len()),
                raw => {
                    let hashes = raw.bytes().filter(|&ch| ch == b'#').count();
                    let close = format!("\"{}", "#".repeat(hashes));
                    tail.find(&close).map_or(text.len(), |at| hit.end() + at + close.len())
                }
            };
            for byte in &mut code[hit.start()..end] {
                if *byte != b'\n' {
                    *byte = b' ';
                }
            }
            next = end;
        }
        String::from_utf8(code).unwrap()
    }
}

fn block_comment_end(text: &str, mut at: usize) -> usize {
    let mut depth = 1;
    while let Some(pair) = text.as_bytes().get(at..at + 2) {
        match pair {
            b"/*" => depth += 1,
            b"*/" => {
                depth -= 1;
                if depth == 0 {
                    return at + 2;
                }
            }
            _ => {
                at += 1;
                continue;
            }
        }
        at += 2;
    }
    text.len()
}

pub fn quoted_end(text: &str, start: usize, quote: u8) -> Option<usize> {
    let mut escaped = false;
    for (index, &byte) in text.as_bytes().iter().enumerate().skip(start) {
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if byte == quote {
            return Some(index + 1);
        }
    }
    None
}
