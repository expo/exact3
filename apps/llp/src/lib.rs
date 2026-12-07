//! Markdown & LLP corpus reader data module over `CoreEngine`'s native `CallHandler`
//! and `exact3/markdown` (LLP 1211 D8, P11).

pub mod corpus;

/// Build-time generated product links for `apps/llp/terminal.contract`.
pub mod terminal_links {
    include!(concat!(env!("OUT_DIR"), "/terminal_links.rs"));
}

use corpus::{count_ci, scan_corpus, Entry};
use exact_markdown::Segment;
use exact_plan::Value;
use exact_terminal::CallHandler;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Compiled terminal entry path.
pub fn terminal_contract_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("terminal.contract")
}

/// Stateful corpus reader answering `start()`, `page(path, find)`, and `index(current, filter)`
/// via `CoreEngine`'s native `Calls::take_calls()` -> `Reply::Called` door.
pub struct LlpReader {
    start_path: String,
    corpora: HashMap<PathBuf, Vec<Entry>>,
}

impl LlpReader {
    pub fn starting_at(path: impl Into<String>) -> Self {
        Self {
            start_path: path.into(),
            corpora: HashMap::new(),
        }
    }

    fn root_for(&self, asked: &str) -> PathBuf {
        let p = Path::new(asked);
        if p.is_dir() {
            p.to_path_buf()
        } else {
            p.parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."))
        }
    }

    fn entries_for(&mut self, root: &Path) -> &[Entry] {
        self.corpora
            .entry(root.to_path_buf())
            .or_insert_with(|| scan_corpus(root))
            .as_slice()
    }

    fn resolve_document(&mut self, asked: &str) -> Option<PathBuf> {
        let p = PathBuf::from(asked);
        if p.is_file() {
            return Some(p);
        }
        let root = self.root_for(asked);
        self.entries_for(&root).first().map(|e| e.path.clone())
    }

    fn build_index(&mut self, current: &str, filter: &str) -> Value {
        let root = self.root_for(current);
        let cur_doc = self.resolve_document(current);
        let entries = self.entries_for(&root);
        let total = entries.len();
        let needle = filter.trim();
        let needle_lower = needle.to_ascii_lowercase();
        let mut ranked: Vec<(u8, usize, Value)> = Vec::new();
        for (idx_pos, e) in entries.iter().enumerate() {
            let num_hits = if needle_lower.is_empty() {
                0
            } else {
                e.number_lower.match_indices(&needle_lower).count()
            };
            let title_hits = if needle_lower.is_empty() {
                0
            } else {
                e.title_lower.match_indices(&needle_lower).count()
            };
            let body_hits = if needle_lower.is_empty() {
                0
            } else {
                e.body_lower.match_indices(&needle_lower).count()
            };
            let hits = num_hits + title_hits + body_hits;
            if !needle_lower.is_empty() && hits == 0 {
                continue;
            }
            let rank = if needle_lower.is_empty() {
                0
            } else if e.number_lower == needle_lower {
                0
            } else if num_hits > 0 {
                1
            } else if title_hits > 0 {
                2
            } else {
                3
            };
            let is_cur = cur_doc.as_ref().is_some_and(|c| c == &e.path);
            ranked.push((
                rank,
                idx_pos,
                Value::record(vec![
                    Value::str(&e.id),
                    Value::str(&e.number),
                    Value::str(&e.title),
                    Value::str(&e.path.to_string_lossy()),
                    Value::str(&e.kind),
                    Value::str(&e.status),
                    Value::Number(e.depth as f64),
                    Value::Bool(is_cur),
                    Value::Number(hits as f64),
                ]),
            ));
        }
        if !needle.is_empty() {
            ranked.sort_by_key(|(rank, pos, _)| (*rank, *pos));
        }
        let shown: Vec<Value> = ranked.into_iter().take(120).map(|(_, _, v)| v).collect();
        let shown_len = shown.len();
        Value::record(vec![
            Value::str(&root.to_string_lossy()),
            Value::Number(total as f64),
            Value::Number(shown_len as f64),
            Value::list(shown),
        ])
    }

    fn build_page(&mut self, asked: &str, find: &str) -> Value {
        let Some(doc_path) = self.resolve_document(asked) else {
            return error_page(asked, format!("No Markdown documents found at `{asked}`"));
        };
        let Ok(content) = std::fs::read_to_string(&doc_path) else {
            return error_page(
                &doc_path.to_string_lossy(),
                format!("Could not read `{}`", doc_path.display()),
            );
        };

        let root = self.root_for(&doc_path.to_string_lossy());
        let entries = self.entries_for(&root).to_vec();
        let pos = entries.iter().position(|e| e.path == doc_path);
        let prev = pos
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| entries.get(i))
            .map(|e| e.path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let next = pos
            .and_then(|i| entries.get(i + 1))
            .map(|e| e.path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let entry = pos.and_then(|i| entries.get(i));
        let number = entry.map(|e| e.number.clone()).unwrap_or_default();
        let mut title = entry.map(|e| e.title.clone()).unwrap_or_else(|| {
            doc_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Document")
                .to_string()
        });
        let kind = entry.map(|e| e.kind.clone()).unwrap_or_default();
        let status = entry.map(|e| e.status.clone()).unwrap_or_default();

        let mut blocks = Vec::new();
        let mut outline = Vec::new();
        let mut links = Vec::new();
        let mut marks = Vec::new();
        let mut hits = 0usize;
        let mut block_idx = 0usize;
        let needle = find.trim();

        let mut push_block =
            |kind: &str, level: usize, label: &str, body: &str, is_heading: bool| {
                let id = format!("b{block_idx}");
                block_idx += 1;
                let h = if needle.is_empty() {
                    0
                } else {
                    count_ci(body, needle) + count_ci(label, needle)
                };
                if h > 0 {
                    hits += h;
                    for _ in 0..h {
                        marks.push(Value::str(&id));
                    }
                }
                if is_heading {
                    outline.push(Value::record(vec![
                        Value::str(&id),
                        Value::str(body),
                        Value::Number(level as f64),
                    ]));
                }
                // Extract links from exact3/markdown pieces for the Links overlay.
                for piece in exact_markdown::pieces(body) {
                    if !piece.href.is_empty() {
                        let resolved = resolve_local_link(&root, &piece.href, &entries);
                        let (href, local, target_title) = match resolved {
                            Some((path_str, t)) => (path_str, true, t),
                            None => (piece.href.clone(), false, piece.href.clone()),
                        };
                        let lid = format!("l{}", links.len());
                        links.push(Value::record(vec![
                            Value::str(&lid),
                            Value::str(&piece.text),
                            Value::Bool(local),
                            Value::str(&href),
                            Value::str(&id),
                            Value::str(&target_title),
                        ]));
                    }
                }
                blocks.push(Value::record(vec![
                    Value::str(&id),
                    Value::str(kind),
                    Value::Number(level as f64),
                    Value::str(label),
                    Value::str(body),
                    Value::Bool(h > 0),
                ]));
            };

        for segment in exact_markdown::segments(&content, 0) {
            match segment {
                Segment::Table { rows } => {
                    let formatted = format_table(&rows);
                    push_block("table", 0, "", &formatted, false);
                }
                Segment::Image { caption, src } => {
                    let text = format!("[image: {caption} ({src})]");
                    push_block("text", 0, "", &text, false);
                }
                Segment::Video { caption, src } => {
                    let text = format!("[video: {caption} ({src})]");
                    push_block("text", 0, "", &text, false);
                }
                Segment::Embed { caption, embed } => {
                    let text = format!("[embed: {caption} ({})]", embed.url);
                    push_block("text", 0, "", &text, false);
                }
                Segment::Text(chunk) => {
                    parse_text_chunk(chunk, &mut title, &mut push_block);
                }
                Segment::Fence { lang, body, .. } => {
                    push_block("code", 0, lang, body.trim_end_matches('\n'), false);
                }
                Segment::Widget { kind, body, .. } => {
                    push_block("code", 0, kind, body.trim_end_matches('\n'), false);
                }
            }
        }

        Value::record(vec![
            Value::str(&doc_path.to_string_lossy()),
            Value::str(&number),
            Value::str(&title),
            Value::str(&kind),
            Value::str(&status),
            Value::str(""),
            Value::Bool(false),
            Value::list(blocks),
            Value::list(outline),
            Value::Number(hits as f64),
            Value::list(marks),
            Value::list(links),
            Value::str(&prev),
            Value::str(&next),
        ])
    }
}

fn parse_text_chunk(
    chunk: &str,
    title: &mut String,
    push_block: &mut impl FnMut(&str, usize, &str, &str, bool),
) {
    let mut lines = chunk.lines().peekable();
    let mut para = Vec::new();
    let flush_para = |para: &mut Vec<String>,
                      push: &mut dyn FnMut(&str, usize, &str, &str, bool)| {
        if !para.is_empty() {
            let text = para.join("\n");
            push("text", 0, "", &text, false);
            para.clear();
        }
    };

    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush_para(&mut para, push_block);
            continue;
        }
        // Fenced code block.
        if let Some(fence_rest) = trimmed.strip_prefix("```") {
            flush_para(&mut para, push_block);
            let lang = fence_rest.trim();
            let mut code = Vec::new();
            for next_line in lines.by_ref() {
                if next_line.trim().starts_with("```") {
                    break;
                }
                code.push(next_line);
            }
            push_block("code", 0, lang, &code.join("\n"), false);
            continue;
        }
        // Horizontal rule.
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            flush_para(&mut para, push_block);
            push_block("rule", 0, "", "", false);
            continue;
        }
        // ATX Heading.
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
            flush_para(&mut para, push_block);
            let heading_text = trimmed[hashes + 1..].trim();
            if hashes == 1 && title.is_empty() {
                *title = heading_text.to_string();
            }
            push_block("heading", hashes, "", heading_text, true);
            continue;
        }
        // LLP metadata header line (`**Label:** value`).
        if let Some(rest) = trimmed.strip_prefix("**") {
            if let Some(colon_end) = rest.find(":**") {
                let label = &rest[..colon_end];
                let val = rest[colon_end + 3..].trim();
                if !label.is_empty() && label.len() <= 20 {
                    flush_para(&mut para, push_block);
                    push_block("meta", 0, &format!("{label}:"), val, false);
                    continue;
                }
            }
        }
        para.push(line.to_string());
    }
    flush_para(&mut para, push_block);
}

fn format_table(rows: &[Vec<&str>]) -> String {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        return String::new();
    }
    let mut widths = vec![1usize; cols];
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            let plain = exact_markdown::plain(cell);
            widths[i] = widths[i].max(plain.trim().chars().count().min(48));
        }
    }
    let mut out = String::new();
    for (r_idx, row) in rows.iter().enumerate() {
        for (c_idx, w) in widths.iter().enumerate() {
            if c_idx > 0 {
                out.push_str(" │ ");
            }
            let raw = row.get(c_idx).copied().unwrap_or("");
            let plain = exact_markdown::plain(raw);
            let cell = plain.trim();
            let truncated: String = cell.chars().take(*w).collect();
            let pad = w.saturating_sub(truncated.chars().count());
            out.push_str(&truncated);
            for _ in 0..pad {
                out.push(' ');
            }
        }
        out.push('\n');
        if r_idx == 0 {
            for (c_idx, w) in widths.iter().enumerate() {
                if c_idx > 0 {
                    out.push_str("─┼─");
                }
                for _ in 0..*w {
                    out.push('─');
                }
            }
            out.push('\n');
        }
    }
    out.trim_end_matches('\n').to_string()
}

fn resolve_local_link(root: &Path, href: &str, entries: &[Entry]) -> Option<(String, String)> {
    if href.starts_with("http://")
        || href.starts_with("https://")
        || href.starts_with("mailto:")
        || href.starts_with('#')
    {
        return None;
    }
    let clean = href.split('#').next().unwrap_or(href);
    let candidate = root.join(clean);
    if let Some(entry) = entries.iter().find(|e| e.path == candidate) {
        return Some((
            entry.path.to_string_lossy().into_owned(),
            if entry.number.is_empty() {
                entry.title.clone()
            } else {
                format!("LLP {} — {}", entry.number, entry.title)
            },
        ));
    }
    if candidate.is_file() {
        return Some((candidate.to_string_lossy().into_owned(), clean.to_string()));
    }
    None
}

fn error_page(path: &str, message: String) -> Value {
    Value::record(vec![
        Value::str(path),
        Value::str(""),
        Value::str("Error"),
        Value::str(""),
        Value::str(""),
        Value::str(&message),
        Value::Bool(true),
        Value::list(Vec::new()),
        Value::list(Vec::new()),
        Value::Number(0.0),
        Value::list(Vec::new()),
        Value::list(Vec::new()),
        Value::str(""),
        Value::str(""),
    ])
}

impl CallHandler for LlpReader {
    fn call(&mut self, source: &str, args: &[Value]) -> Result<Value, String> {
        match source {
            "start" => Ok(Value::record(vec![Value::str(&self.start_path)])),
            "page" => {
                let path = args.first().and_then(Value::as_str).unwrap_or("");
                let find = args.get(1).and_then(Value::as_str).unwrap_or("");
                Ok(self.build_page(path, find))
            }
            "index" => {
                let current = args.first().and_then(Value::as_str).unwrap_or("");
                let filter = args.get(1).and_then(Value::as_str).unwrap_or("");
                Ok(self.build_index(current, filter))
            }
            other => Err(format!("unknown llp reader source `{other}`")),
        }
    }
}
