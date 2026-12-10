//! Authoritative Rust document buffer, undo/redo history, register, search, and
//! path-scoped file I/O for `apps/vim` (LLP 1211 D9).
//!
//! All document content lives in Rust so a JavaScript containment fault (OOM,
//! runaway timeout, or uncaught exception) cannot corrupt or lose the user's buffer.

use std::path::{Path, PathBuf};

/// Minimal edit delta so untouched text is never copied on undo/redo.
#[derive(Clone, Debug)]
enum EditOp {
    Inline {
        row: usize,
        byte_start: usize,
        new_len: usize,
        replaced: String,
    },
    SplitLine {
        row: usize,
        byte_pos: usize,
    },
    JoinLines {
        row: usize,
    },
    Lines {
        start: usize,
        new_len: usize,
        replaced: Vec<String>,
    },
}

#[derive(Clone, Debug)]
struct UndoDelta {
    op: EditOp,
    row: usize,
    col: usize,
    rev: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Register {
    pub text: String,
    pub linewise: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub row: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug)]
pub struct Buffer {
    pub lines: Vec<String>,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    pub register: Register,
    pub search_query: String,
    pub search_hits: Vec<SearchHit>,
    rev: u64,
    next_rev: u64,
    saved_rev: u64,
    undo: Vec<UndoDelta>,
    redo: Vec<UndoDelta>,
    #[cfg(test)]
    search_prefix_bytes: usize,
}

impl Default for Buffer {
    fn default() -> Self {
        Self::from_text("", None)
    }
}

impl Buffer {
    pub fn from_text(text: &str, path: Option<PathBuf>) -> Self {
        let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        if lines.len() > 1 && lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        for l in &mut lines {
            if l.ends_with('\r') {
                l.pop();
            }
        }
        Self {
            lines,
            path,
            dirty: false,
            register: Register::default(),
            search_query: String::new(),
            search_hits: Vec::new(),
            rev: 0,
            next_rev: 1,
            saved_rev: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            #[cfg(test)]
            search_prefix_bytes: 0,
        }
    }

    pub fn open_file(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::from_text("", Some(path.to_path_buf())));
        }
        let content =
            std::fs::read_to_string(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        Ok(Self::from_text(&content, Some(path.to_path_buf())))
    }

    pub fn save(&mut self, target: Option<&Path>) -> Result<String, String> {
        let dest = match target {
            Some(p) => p.to_path_buf(),
            None => self
                .path
                .clone()
                .ok_or_else(|| "E32: No file name".to_string())?,
        };
        let mut out = self.lines.join("\n");
        out.push('\n');
        std::fs::write(&dest, out.as_bytes())
            .map_err(|e| format!("write {}: {e}", dest.display()))?;
        if target.is_some() {
            self.path = Some(dest.clone());
        }
        self.saved_rev = self.rev;
        self.sync_dirty();
        Ok(format!(
            "\"{}\" {}L, {}B written",
            dest.display(),
            self.lines.len(),
            out.len()
        ))
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn line(&self, row: usize) -> &str {
        self.lines.get(row).map(String::as_str).unwrap_or("")
    }

    pub fn line_char_len(&self, row: usize) -> usize {
        self.line(row).chars().count()
    }

    pub fn clamp_pos(&self, row: usize, col: usize, insert_mode: bool) -> (usize, usize) {
        let r = row.min(self.lines.len().saturating_sub(1));
        let len = self.line_char_len(r);
        let c = if insert_mode {
            col.min(len)
        } else if len == 0 {
            0
        } else {
            col.min(len - 1)
        };
        (r, c)
    }

    fn sync_dirty(&mut self) {
        self.dirty = self.saved_rev != self.rev;
    }

    fn record_edit(&mut self, op: EditOp, row: usize, col: usize) {
        let prev_rev = self.rev;
        self.undo.push(UndoDelta {
            op,
            row,
            col,
            rev: prev_rev,
        });
        if self.undo.len() > 256 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.rev = self.next_rev;
        self.next_rev += 1;
        self.sync_dirty();
        self.refresh_search();
    }

    fn apply_delta(
        &mut self,
        delta: UndoDelta,
        cur_row: usize,
        cur_col: usize,
    ) -> (UndoDelta, (usize, usize)) {
        let inverse_op = match delta.op {
            EditOp::Inline {
                row,
                byte_start,
                new_len,
                replaced,
            } => {
                let byte_end = byte_start + new_len;
                let restored_len = replaced.len();
                let current = self.lines[row][byte_start..byte_end].to_string();
                self.lines[row].replace_range(byte_start..byte_end, &replaced);
                EditOp::Inline {
                    row,
                    byte_start,
                    new_len: restored_len,
                    replaced: current,
                }
            }
            EditOp::SplitLine { row, byte_pos } => {
                let tail = self.lines[row].split_off(byte_pos);
                self.lines.insert(row + 1, tail);
                EditOp::JoinLines { row }
            }
            EditOp::JoinLines { row } => {
                let byte_pos = self.lines[row].len();
                let tail = self.lines.remove(row + 1);
                self.lines[row].push_str(&tail);
                EditOp::SplitLine { row, byte_pos }
            }
            EditOp::Lines {
                start,
                new_len,
                replaced,
            } => {
                let end = start + new_len;
                let restored_len = replaced.len();
                let current: Vec<String> = self.lines.splice(start..end, replaced).collect();
                EditOp::Lines {
                    start,
                    new_len: restored_len,
                    replaced: current,
                }
            }
        };
        let inverse = UndoDelta {
            op: inverse_op,
            row: cur_row,
            col: cur_col,
            rev: self.rev,
        };
        self.rev = delta.rev;
        self.sync_dirty();
        self.refresh_search();
        let pos = self.clamp_pos(delta.row, delta.col, false);
        (inverse, pos)
    }

    fn byte_index(s: &str, char_col: usize) -> usize {
        s.char_indices()
            .nth(char_col)
            .map(|(i, _)| i)
            .unwrap_or(s.len())
    }

    pub fn insert_text(&mut self, row: usize, col: usize, text: &str) {
        let (r, c) = self.clamp_pos(row, col, true);
        let b = Self::byte_index(&self.lines[r], c);
        self.lines[r].insert_str(b, text);
        self.record_edit(
            EditOp::Inline {
                row: r,
                byte_start: b,
                new_len: text.len(),
                replaced: String::new(),
            },
            r,
            c,
        );
    }

    pub fn insert_newline(&mut self, row: usize, col: usize) {
        let (r, c) = self.clamp_pos(row, col, true);
        let b = Self::byte_index(&self.lines[r], c);
        let tail = self.lines[r].split_off(b);
        self.lines.insert(r + 1, tail);
        self.record_edit(EditOp::JoinLines { row: r }, r, c);
    }

    pub fn backspace(&mut self, row: usize, col: usize) -> (usize, usize) {
        let (r, c) = self.clamp_pos(row, col, true);
        if c > 0 {
            let start = Self::byte_index(&self.lines[r], c - 1);
            let end = Self::byte_index(&self.lines[r], c);
            let removed = self.lines[r][start..end].to_string();
            self.lines[r].replace_range(start..end, "");
            self.record_edit(
                EditOp::Inline {
                    row: r,
                    byte_start: start,
                    new_len: 0,
                    replaced: removed,
                },
                r,
                c,
            );
            (r, c - 1)
        } else if r > 0 {
            let join_byte = self.lines[r - 1].len();
            let removed = self.lines.remove(r);
            let prev_len = self.line_char_len(r - 1);
            self.lines[r - 1].push_str(&removed);
            self.record_edit(
                EditOp::SplitLine {
                    row: r - 1,
                    byte_pos: join_byte,
                },
                r,
                c,
            );
            (r - 1, prev_len)
        } else {
            (r, c)
        }
    }

    pub fn delete_char(&mut self, row: usize, col: usize) {
        let (r, c) = self.clamp_pos(row, col, true);
        let len = self.line_char_len(r);
        if c < len {
            let start = Self::byte_index(&self.lines[r], c);
            let end = Self::byte_index(&self.lines[r], c + 1);
            let removed = self.lines[r][start..end].to_string();
            self.lines[r].replace_range(start..end, "");
            self.register = Register {
                text: removed.clone(),
                linewise: false,
            };
            self.record_edit(
                EditOp::Inline {
                    row: r,
                    byte_start: start,
                    new_len: 0,
                    replaced: removed,
                },
                r,
                c,
            );
        }
    }

    pub fn replace_char(&mut self, row: usize, col: usize, ch: &str) {
        let (r, c) = self.clamp_pos(row, col, false);
        let len = self.line_char_len(r);
        if c < len {
            let start = Self::byte_index(&self.lines[r], c);
            let end = Self::byte_index(&self.lines[r], c + 1);
            let removed = self.lines[r][start..end].to_string();
            self.lines[r].replace_range(start..end, ch);
            self.record_edit(
                EditOp::Inline {
                    row: r,
                    byte_start: start,
                    new_len: ch.len(),
                    replaced: removed,
                },
                r,
                c,
            );
        }
    }

    pub fn open_line_below(&mut self, row: usize) {
        let r = row.min(self.lines.len().saturating_sub(1));
        self.lines.insert(r + 1, String::new());
        self.record_edit(
            EditOp::Lines {
                start: r + 1,
                new_len: 1,
                replaced: Vec::new(),
            },
            r,
            0,
        );
    }

    pub fn open_line_above(&mut self, row: usize) {
        let r = row.min(self.lines.len().saturating_sub(1));
        self.lines.insert(r, String::new());
        self.record_edit(
            EditOp::Lines {
                start: r,
                new_len: 1,
                replaced: Vec::new(),
            },
            r,
            0,
        );
    }

    pub fn yank_range(
        &mut self,
        sr: usize,
        sc: usize,
        er: usize,
        ec: usize,
        linewise: bool,
    ) -> String {
        let max_r = self.lines.len().saturating_sub(1);
        let sr = sr.min(max_r);
        let er = er.min(max_r).max(sr);
        if linewise {
            let text = self.lines[sr..=er].join("\n");
            let n = er - sr + 1;
            self.register = Register {
                text,
                linewise: true,
            };
            format!("{n} line{} yanked", if n == 1 { "" } else { "s" })
        } else if sr == er {
            let start = Self::byte_index(&self.lines[sr], sc);
            let end = Self::byte_index(&self.lines[sr], ec.max(sc));
            self.register = Register {
                text: self.lines[sr][start..end].to_string(),
                linewise: false,
            };
            "yanked".into()
        } else {
            let mut out = String::new();
            let s0 = Self::byte_index(&self.lines[sr], sc);
            out.push_str(&self.lines[sr][s0..]);
            for r in (sr + 1)..er {
                out.push('\n');
                out.push_str(&self.lines[r]);
            }
            out.push('\n');
            let e0 = Self::byte_index(&self.lines[er], ec);
            out.push_str(&self.lines[er][..e0]);
            self.register = Register {
                text: out,
                linewise: false,
            };
            "yanked".into()
        }
    }

    pub fn delete_range(
        &mut self,
        sr: usize,
        sc: usize,
        er: usize,
        ec: usize,
        linewise: bool,
        to_insert: bool,
    ) -> (usize, usize) {
        let max_r = self.lines.len().saturating_sub(1);
        let sr = sr.min(max_r);
        let er = er.min(max_r).max(sr);
        let _ = self.yank_range(sr, sc, er, ec, linewise);
        if linewise {
            if to_insert {
                let replaced: Vec<String> = self.lines.splice(sr..=er, [String::new()]).collect();
                self.record_edit(
                    EditOp::Lines {
                        start: sr,
                        new_len: 1,
                        replaced,
                    },
                    sr,
                    sc,
                );
                return (sr, 0);
            }
            let replaced: Vec<String> = self.lines.drain(sr..=er).collect();
            let new_len = if self.lines.is_empty() {
                self.lines.push(String::new());
                1
            } else {
                0
            };
            self.record_edit(
                EditOp::Lines {
                    start: sr,
                    new_len,
                    replaced,
                },
                sr,
                sc,
            );
            let nr = sr.min(self.lines.len() - 1);
            return (nr, 0);
        }
        if sr == er {
            let start = Self::byte_index(&self.lines[sr], sc);
            let end = Self::byte_index(&self.lines[sr], ec.max(sc));
            let removed = self.lines[sr][start..end].to_string();
            self.lines[sr].replace_range(start..end, "");
            self.record_edit(
                EditOp::Inline {
                    row: sr,
                    byte_start: start,
                    new_len: 0,
                    replaced: removed,
                },
                sr,
                sc,
            );
        } else {
            let old_first = self.lines[sr].clone();
            let s0 = Self::byte_index(&self.lines[sr], sc);
            let e0 = Self::byte_index(&self.lines[er], ec);
            let tail = self.lines[er][e0..].to_string();
            self.lines[sr].truncate(s0);
            self.lines[sr].push_str(&tail);
            let mut replaced = Vec::with_capacity(er - sr + 1);
            replaced.push(old_first);
            replaced.extend(self.lines.drain((sr + 1)..=er));
            self.record_edit(
                EditOp::Lines {
                    start: sr,
                    new_len: 1,
                    replaced,
                },
                sr,
                sc,
            );
        }
        self.clamp_pos(sr, sc, to_insert)
    }

    pub fn paste(&mut self, row: usize, col: usize, after: bool) -> (usize, usize) {
        if self.register.text.is_empty() && !self.register.linewise {
            return (row, col);
        }
        let (r, c) = self.clamp_pos(row, col, false);
        if self.register.linewise {
            let new_lines: Vec<String> =
                self.register.text.split('\n').map(str::to_owned).collect();
            let new_len = new_lines.len();
            let insert_at = if after { r + 1 } else { r };
            self.lines.splice(insert_at..insert_at, new_lines);
            self.record_edit(
                EditOp::Lines {
                    start: insert_at,
                    new_len,
                    replaced: Vec::new(),
                },
                r,
                c,
            );
            (insert_at, 0)
        } else {
            let len = self.line_char_len(r);
            let insert_col = if after && len > 0 { c + 1 } else { c };
            let b = Self::byte_index(&self.lines[r], insert_col);
            let text = self.register.text.clone();
            if !text.contains('\n') {
                let added = text.chars().count();
                self.lines[r].insert_str(b, &text);
                self.record_edit(
                    EditOp::Inline {
                        row: r,
                        byte_start: b,
                        new_len: text.len(),
                        replaced: String::new(),
                    },
                    r,
                    c,
                );
                (r, insert_col + added.saturating_sub(1))
            } else {
                let old = self.lines[r].clone();
                let tail = self.lines[r].split_off(b);
                let mut parts: Vec<String> = text.split('\n').map(str::to_owned).collect();
                let new_len = parts.len();
                if let Some(first) = parts.first() {
                    self.lines[r].push_str(first);
                }
                if let Some(last) = parts.last_mut() {
                    last.push_str(&tail);
                }
                if parts.len() > 1 {
                    self.lines
                        .splice((r + 1)..(r + 1), parts.into_iter().skip(1));
                }
                self.record_edit(
                    EditOp::Lines {
                        start: r,
                        new_len,
                        replaced: vec![old],
                    },
                    r,
                    c,
                );
                (r, insert_col)
            }
        }
    }

    pub fn undo(&mut self, cur_row: usize, cur_col: usize) -> Option<(usize, usize)> {
        let delta = self.undo.pop()?;
        let (inverse, pos) = self.apply_delta(delta, cur_row, cur_col);
        self.redo.push(inverse);
        Some(pos)
    }

    pub fn redo(&mut self, cur_row: usize, cur_col: usize) -> Option<(usize, usize)> {
        let delta = self.redo.pop()?;
        let (inverse, pos) = self.apply_delta(delta, cur_row, cur_col);
        self.undo.push(inverse);
        Some(pos)
    }

    pub fn set_search(&mut self, query: &str) {
        self.search_query = query.to_string();
        self.refresh_search();
    }

    pub fn refresh_search(&mut self) {
        self.search_hits.clear();
        #[cfg(test)]
        {
            self.search_prefix_bytes = 0;
        }
        if self.search_query.is_empty() {
            return;
        }
        let q = &self.search_query;
        let q_chars = q.chars().count();
        for (row, line) in self.lines.iter().enumerate() {
            let mut offset = 0usize;
            let mut char_offset = 0usize;
            while let Some(pos) = line[offset..].find(q) {
                let byte_start = offset + pos;
                let skipped = &line[offset..byte_start];
                #[cfg(test)]
                {
                    self.search_prefix_bytes += skipped.len();
                }
                char_offset += skipped.chars().count();
                self.search_hits.push(SearchHit {
                    row,
                    start: char_offset,
                    end: char_offset + q_chars,
                });
                offset = byte_start + q.len();
                char_offset += q_chars;
                if offset >= line.len() {
                    break;
                }
            }
        }
    }

    pub fn next_search_hit(
        &self,
        row: usize,
        col: usize,
        forward: bool,
    ) -> Option<(usize, usize, usize, usize)> {
        if self.search_hits.is_empty() {
            return None;
        }
        let total = self.search_hits.len();
        if forward {
            for (idx, h) in self.search_hits.iter().enumerate() {
                if h.row > row || (h.row == row && h.start > col) {
                    return Some((h.row, h.start, idx + 1, total));
                }
            }
            let h = &self.search_hits[0];
            Some((h.row, h.start, 1, total))
        } else {
            for (idx, h) in self.search_hits.iter().enumerate().rev() {
                if h.row < row || (h.row == row && h.start < col) {
                    return Some((h.row, h.start, idx + 1, total));
                }
            }
            let h = &self.search_hits[total - 1];
            Some((h.row, h.start, total, total))
        }
    }

    #[cfg(test)]
    fn undo_retained_bytes(&self) -> usize {
        self.undo
            .iter()
            .chain(self.redo.iter())
            .map(|delta| match &delta.op {
                EditOp::Inline { replaced, .. } => replaced.len(),
                EditOp::SplitLine { .. } | EditOp::JoinLines { .. } => 0,
                EditOp::Lines { replaced, .. } => replaced.iter().map(String::len).sum(),
            })
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "exact_vim_buf_{label}_{}_{}",
            std::process::id(),
            nanos
        ))
    }

    #[test]
    fn failed_alternate_write_preserves_original_destination() {
        let dir = unique_temp_dir("failed_write");
        std::fs::create_dir_all(&dir).unwrap();
        let orig = dir.join("orig.txt");
        std::fs::write(&orig, "original\n").unwrap();

        let mut buf = Buffer::open_file(&orig).expect("open original");
        buf.insert_text(0, 8, " edited");
        assert!(buf.dirty);

        let missing = dir.join("missing-directory").join("out.txt");
        let err = buf
            .save(Some(&missing))
            .expect_err("write into missing directory must fail");
        assert!(err.contains("write "), "unexpected error: {err}");
        assert_eq!(buf.path.as_deref(), Some(orig.as_path()));
        assert!(buf.dirty);

        buf.save(None)
            .expect("subsequent :w must still save to original path");
        assert_eq!(buf.path.as_deref(), Some(orig.as_path()));
        assert!(!buf.dirty);
        assert_eq!(std::fs::read_to_string(&orig).unwrap(), "original edited\n");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_tracks_multibyte_and_dense_single_line_columns_linearly() {
        // Multibyte UTF-8 characters before and between matches.
        let mut buf = Buffer::from_text("αβγ needle 日本語 needle 😀needle", None);
        buf.set_search("needle");
        assert_eq!(
            buf.search_hits,
            vec![
                SearchHit {
                    row: 0,
                    start: 4,
                    end: 10,
                },
                SearchHit {
                    row: 0,
                    start: 15,
                    end: 21,
                },
                SearchHit {
                    row: 0,
                    start: 23,
                    end: 29,
                },
            ]
        );

        // Dense multibyte query matches.
        buf.set_search("日");
        assert_eq!(
            buf.search_hits,
            vec![SearchHit {
                row: 0,
                start: 11,
                end: 12,
            }]
        );

        // Large single-line input where every character matches: exact columns and O(N) prefix scan.
        let n = 40_000usize;
        let repeated = "a".repeat(n);
        let mut large = Buffer::from_text(&repeated, None);
        large.set_search("a");
        assert_eq!(large.search_hits.len(), n);
        assert!(
            large.search_prefix_bytes <= repeated.len(),
            "expected linear prefix counting (<= {} bytes), scanned {}",
            repeated.len(),
            large.search_prefix_bytes
        );
        assert_eq!(
            large.search_hits[0],
            SearchHit {
                row: 0,
                start: 0,
                end: 1,
            }
        );
        assert_eq!(
            large.search_hits[n / 2],
            SearchHit {
                row: 0,
                start: n / 2,
                end: n / 2 + 1,
            }
        );
        assert_eq!(
            large.search_hits[n - 1],
            SearchHit {
                row: 0,
                start: n - 1,
                end: n,
            }
        );

        // Interleaved multibyte text: prefix bytes scanned cannot exceed total line byte length.
        let interleaved = "αa".repeat(10_000);
        let mut multi = Buffer::from_text(&interleaved, None);
        multi.set_search("a");
        assert_eq!(multi.search_hits.len(), 10_000);
        assert_eq!(
            multi.search_hits[9_999],
            SearchHit {
                row: 0,
                start: 19_999,
                end: 20_000,
            }
        );
        assert!(
            multi.search_prefix_bytes <= interleaved.len(),
            "expected linear prefix counting (<= {} bytes), scanned {}",
            interleaved.len(),
            multi.search_prefix_bytes
        );
    }

    #[test]
    fn undo_history_does_not_copy_untouched_lines() {
        let large_len = 1024 * 1024;
        let large_line = "x".repeat(large_len);
        let mut text = String::with_capacity(large_len + 4);
        text.push_str(&large_line);
        text.push_str("\na\n");

        let mut buf = Buffer::from_text(&text, None);
        let initial_ptr = buf.lines[0].as_ptr();

        let edits = 128usize;
        for i in 0..edits {
            buf.insert_text(1, i + 1, "b");
        }
        assert_eq!(buf.lines[0].len(), large_len);
        assert_eq!(buf.lines[0].as_ptr(), initial_ptr);
        assert_eq!(buf.lines[1].len(), 1 + edits);

        // Single-character inserts retain zero replaced text; untouched 1 MiB line is never copied.
        let retained = buf.undo_retained_bytes();
        assert_eq!(
            retained, 0,
            "inline inserts should not retain copied line text; got {retained} bytes"
        );

        for _ in 0..edits {
            assert!(buf.undo(1, 0).is_some());
        }
        assert_eq!(buf.lines[0], large_line);
        assert_eq!(buf.lines[1], "a");
        assert!(!buf.dirty);
        assert_eq!(
            buf.undo_retained_bytes(),
            edits,
            "redo history should retain only the {edits} inserted bytes"
        );

        for _ in 0..edits {
            assert!(buf.redo(1, 0).is_some());
        }
        assert_eq!(buf.lines[0], large_line);
        assert_eq!(buf.lines[1], format!("a{}", "b".repeat(edits)));
        assert!(buf.dirty);
        assert_eq!(buf.undo_retained_bytes(), 0);

        // Editing the 1 MiB line itself also records only the inline byte delta.
        buf.insert_text(0, 0, "Z");
        assert_eq!(buf.undo_retained_bytes(), 0);
        assert!(buf.undo(0, 1).is_some());
        assert_eq!(buf.lines[0], large_line);
        assert_eq!(buf.undo_retained_bytes(), 1);
    }

    #[test]
    fn undo_redo_tracks_save_point_including_branched_history() {
        let dir = unique_temp_dir("save_point");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("doc.txt");
        std::fs::write(&file, "original\n").unwrap();

        // (a) open -> edit -> undo returns to clean save point.
        let mut buf = Buffer::open_file(&file).expect("open");
        assert!(!buf.dirty);
        buf.insert_text(0, 0, "X");
        assert!(buf.dirty);
        assert!(buf.undo(0, 1).is_some());
        assert_eq!(buf.lines[0], "original");
        assert!(!buf.dirty);

        // (b) edit -> save -> undo -> dirty -> redo -> clean.
        buf.insert_text(0, 8, "!");
        assert!(buf.dirty);
        buf.save(None).expect("save edited");
        assert!(!buf.dirty);
        assert!(buf.undo(0, 9).is_some());
        assert_eq!(buf.lines[0], "original");
        assert!(buf.dirty);
        assert!(buf.redo(0, 8).is_some());
        assert_eq!(buf.lines[0], "original!");
        assert!(!buf.dirty);

        // (c) edit -> save -> undo -> branching edit -> undo stays dirty
        // because the saved revision lived on the discarded redo branch.
        buf.insert_text(0, 9, "?");
        buf.save(None).expect("save second");
        assert!(!buf.dirty);
        assert!(buf.undo(0, 10).is_some());
        assert!(buf.dirty);
        buf.insert_text(0, 9, "*");
        assert!(buf.dirty);
        assert!(buf.undo(0, 10).is_some());
        assert_eq!(buf.lines[0], "original!");
        assert!(buf.dirty);
        assert!(buf.redo(0, 9).is_some());
        assert_eq!(buf.lines[0], "original!*");
        assert!(buf.dirty);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn undo_redo_round_trip_across_all_line_edit_operations() {
        let mut buf = Buffer::from_text("one\ntwo\nthree\n", None);
        let original = buf.text();

        buf.insert_newline(0, 2);
        buf.backspace(1, 0);
        buf.backspace(0, 2);
        buf.delete_char(1, 0);
        buf.replace_char(1, 0, "T");
        buf.open_line_below(1);
        buf.open_line_above(0);
        buf.delete_range(0, 0, 1, 0, true, false);
        buf.delete_range(0, 0, 0, 0, true, true);
        buf.delete_range(0, 0, 1, 1, false, false);
        buf.paste(0, 0, true);
        buf.register = Register {
            text: "alpha\nbeta".into(),
            linewise: false,
        };
        buf.paste(0, 0, false);
        buf.delete_range(0, 0, buf.lines.len() - 1, 0, true, false);

        let edited = buf.text();
        let mut steps = 0;
        while buf.undo(0, 0).is_some() {
            steps += 1;
        }
        assert_eq!(steps, 13);
        assert_eq!(buf.text(), original);
        assert!(!buf.dirty);

        for _ in 0..steps {
            assert!(buf.redo(0, 0).is_some());
        }
        assert_eq!(buf.text(), edited);
        assert!(buf.dirty);
    }
}
