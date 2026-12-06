//! Basic modal Vim editor for Exact 3's terminal host (LLP 1211 D9).
//!
//! Combines a pure TypeScript modal reducer (`apps/vim/app.ts`) running on Exact 3's
//! stateless `ibex3` `RealmTemplate` carrier with an authoritative Rust document
//! buffer, undo/redo history, search index, and path-scoped file I/O.

pub mod buffer;

/// Build-time generated product links for `apps/vim/terminal.contract`.
pub mod terminal_links {
    include!(concat!(env!("OUT_DIR"), "/terminal_links.rs"));
}

use buffer::Buffer;
use exact_plan::{Items, Value};
use exact_terminal::ibex::{
    BytecodeFormat, CallSignature, CompiledModule, EngineConfig, IbexModule, RuntimeFault, Shape,
};
use exact_terminal::CallHandler;
use std::path::{Path, PathBuf};

/// Precompiled `ibex3` bytecode for `apps/vim/app.ts` (built in `build.rs`).
pub const APP_IBC_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/app.ibc"));

/// Embedded TypeScript modal reducer source (`apps/vim/app.ts`).
pub const APP_TS_SOURCE: &str = include_str!("../app.ts");

/// Construct the default precompiled `app.ts` module.
pub fn precompiled_app_module() -> CompiledModule {
    CompiledModule {
        name: "app.ts".into(),
        format: BytecodeFormat::Ibex,
        bytes: APP_IBC_BYTES.to_vec(),
    }
}

/// Path to `apps/vim/terminal.contract`.
pub fn terminal_contract_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("terminal.contract")
}

fn modal_state_shape() -> Shape {
    Shape::Record(vec![
        ("mode".into(), Shape::String),
        ("row".into(), Shape::Number),
        ("col".into(), Shape::Number),
        ("count".into(), Shape::String),
        ("pending".into(), Shape::String),
        ("anchorRow".into(), Shape::Number),
        ("anchorCol".into(), Shape::Number),
        ("cmd".into(), Shape::String),
        ("lastSearch".into(), Shape::String),
        ("help".into(), Shape::Bool),
    ])
}

fn intent_shape() -> Shape {
    Shape::Record(vec![
        ("kind".into(), Shape::String),
        ("text".into(), Shape::String),
        ("startRow".into(), Shape::Number),
        ("startCol".into(), Shape::Number),
        ("endRow".into(), Shape::Number),
        ("endCol".into(), Shape::Number),
        ("linewise".into(), Shape::Bool),
        ("toInsert".into(), Shape::Bool),
        ("after".into(), Shape::Bool),
        ("forward".into(), Shape::Bool),
    ])
}

fn step_signature() -> CallSignature {
    CallSignature {
        args: vec![
            modal_state_shape(),
            Shape::String,
            Shape::String,
            Shape::Number,
            Shape::Number,
        ],
        result: Some(Shape::Record(vec![
            ("state".into(), modal_state_shape()),
            ("intents".into(), Shape::List(Box::new(intent_shape()))),
            ("message".into(), Shape::String),
        ])),
    }
}

/// Serializable modal state passed across the stateless `ibex3` seam.
#[derive(Clone, Debug)]
pub struct ModalState {
    pub mode: String,
    pub row: usize,
    pub col: usize,
    pub count: String,
    pub pending: String,
    pub anchor_row: usize,
    pub anchor_col: usize,
    pub cmd: String,
    pub last_search: String,
    pub help: bool,
}

impl Default for ModalState {
    fn default() -> Self {
        Self {
            mode: "normal".into(),
            row: 0,
            col: 0,
            count: String::new(),
            pending: String::new(),
            anchor_row: 0,
            anchor_col: 0,
            cmd: String::new(),
            last_search: String::new(),
            help: false,
        }
    }
}

impl ModalState {
    fn to_value(&self) -> Value {
        Value::Record(Items::from(vec![
            Value::str(&self.mode),
            Value::Number(self.row as f64),
            Value::Number(self.col as f64),
            Value::str(&self.count),
            Value::str(&self.pending),
            Value::Number(self.anchor_row as f64),
            Value::Number(self.anchor_col as f64),
            Value::str(&self.cmd),
            Value::str(&self.last_search),
            Value::Bool(self.help),
        ]))
    }

    fn from_value(v: &Value) -> Option<Self> {
        let Value::Record(f) = v else {
            return None;
        };
        if f.len() < 10 {
            return None;
        }
        Some(Self {
            mode: slot_str(f, 0).unwrap_or_else(|| "normal".into()),
            row: slot_usize(f, 1).unwrap_or(0),
            col: slot_usize(f, 2).unwrap_or(0),
            count: slot_str(f, 3).unwrap_or_default(),
            pending: slot_str(f, 4).unwrap_or_default(),
            anchor_row: slot_usize(f, 5).unwrap_or(0),
            anchor_col: slot_usize(f, 6).unwrap_or(0),
            cmd: slot_str(f, 7).unwrap_or_default(),
            last_search: slot_str(f, 8).unwrap_or_default(),
            help: slot_bool(f, 9).unwrap_or(false),
        })
    }
}

/// Host-side modal editor wiring stateless `ibex3` `RealmTemplate` + Rust `Buffer`.
pub struct VimHost {
    pub buffer: Buffer,
    pub modal: ModalState,
    pub message: String,
    pub top_row: usize,
    pub view_cols: usize,
    pub view_rows: usize,
    pub quit_requested: bool,
    pub last_seq: i64,
    pub js_faults: u64,
    signature: CallSignature,
    reducer: IbexModule,
}

impl VimHost {
    pub fn new(buffer: Buffer, cols: usize, rows: usize) -> Result<Self, String> {
        Self::with_module(
            buffer,
            cols,
            rows,
            precompiled_app_module(),
            EngineConfig::default(),
        )
    }

    /// Construct a `VimHost` with a precompiled `.ibc` module and custom `EngineConfig`
    /// (used for containment-fault testing without linking the TS compiler into the binary).
    pub fn with_module(
        buffer: Buffer,
        cols: usize,
        rows: usize,
        module: CompiledModule,
        config: EngineConfig,
    ) -> Result<Self, String> {
        let reducer = IbexModule::new(module, config)?;
        let message = match &buffer.path {
            Some(p) => format!("\"{}\" {}L", p.display(), buffer.lines.len()),
            None => "[No Name]".into(),
        };
        Ok(Self {
            buffer,
            modal: ModalState::default(),
            message,
            top_row: 0,
            view_cols: cols.max(10),
            view_rows: rows.max(4),
            quit_requested: false,
            last_seq: 0,
            js_faults: 0,
            signature: step_signature(),
            reducer,
        })
    }

    pub fn open_file(path: &Path, cols: usize, rows: usize) -> Result<Self, String> {
        let buf = Buffer::open_file(path)?;
        Self::new(buf, cols, rows)
    }

    /// Swap the compiled `.ibc` module (for containment-fault tests without recreating the buffer).
    pub fn replace_module(&mut self, module: CompiledModule) {
        self.reducer.replace_module(module);
    }

    /// Number of Pair C `RealmTemplate` zero-`mmap` resets performed by `ibex3`.
    pub fn template_resets(&self) -> u64 {
        self.reducer.template_resets()
    }

    fn text_rows(&self) -> usize {
        self.view_rows.saturating_sub(2).max(1)
    }

    fn gutter_width(&self) -> usize {
        let digits = self.buffer.lines.len().max(1).to_string().len().max(3);
        digits + 1
    }

    /// Run one keystroke through stateless `ibex3` `step(...)` and apply its intents.
    pub fn process_key(&mut self, chord: &str) {
        let prev_row = self.modal.row;
        let prev_col = self.modal.col;
        self.process_key_with_prev(chord, prev_row, prev_col);
    }

    fn handle_js_fault(&mut self, fault: RuntimeFault) {
        self.js_faults = self.reducer.faults();
        self.message = format!(
            "{} reducer fault: {fault} (buffer preserved)",
            fault.prefix()
        );
    }

    fn apply_intent_with_prev(&mut self, intent: &Value, prev_row: usize, prev_col: usize) {
        let Value::Record(f) = intent else {
            return;
        };
        if f.len() < 10 {
            return;
        }
        let kind = slot_str(f, 0).unwrap_or_default();
        match kind.as_str() {
            "insert_char" => {
                let text = slot_str(f, 1).unwrap_or_default();
                self.buffer.insert_text(prev_row, prev_col, &text);
            }
            "insert_newline" => {
                self.buffer.insert_newline(prev_row, prev_col);
                self.modal.row = prev_row + 1;
                self.modal.col = 0;
            }
            "backspace" => {
                let (nr, nc) = self.buffer.backspace(prev_row, prev_col);
                self.modal.row = nr;
                self.modal.col = nc;
            }
            "delete_char" => {
                self.buffer.delete_char(prev_row, prev_col);
            }
            "replace_char" => {
                let text = slot_str(f, 1).unwrap_or_default();
                self.buffer.replace_char(prev_row, prev_col, &text);
            }
            "open_line_below" => {
                self.buffer.open_line_below(prev_row);
                self.modal.row = prev_row + 1;
                self.modal.col = 0;
            }
            "open_line_above" => {
                self.buffer.open_line_above(prev_row);
                self.modal.row = prev_row;
                self.modal.col = 0;
            }
            "delete_range" => {
                let sr = slot_usize(f, 2).unwrap_or(prev_row);
                let sc = slot_usize(f, 3).unwrap_or(prev_col);
                let er = slot_usize(f, 4).unwrap_or(prev_row);
                let ec = slot_usize(f, 5).unwrap_or(prev_col);
                let linewise = slot_bool(f, 6).unwrap_or(false);
                let to_insert = slot_bool(f, 7).unwrap_or(false);
                let (nr, nc) = self
                    .buffer
                    .delete_range(sr, sc, er, ec, linewise, to_insert);
                self.modal.row = nr;
                self.modal.col = nc;
            }
            "yank_range" => {
                let sr = slot_usize(f, 2).unwrap_or(prev_row);
                let sc = slot_usize(f, 3).unwrap_or(prev_col);
                let er = slot_usize(f, 4).unwrap_or(prev_row);
                let ec = slot_usize(f, 5).unwrap_or(prev_col);
                let linewise = slot_bool(f, 6).unwrap_or(false);
                self.message = self.buffer.yank_range(sr, sc, er, ec, linewise);
            }
            "paste" => {
                let after = slot_bool(f, 8).unwrap_or(true);
                let (nr, nc) = self.buffer.paste(prev_row, prev_col, after);
                self.modal.row = nr;
                self.modal.col = nc;
            }
            "undo" => match self.buffer.undo(prev_row, prev_col) {
                Some((nr, nc)) => {
                    self.modal.row = nr;
                    self.modal.col = nc;
                    self.message = "undone".into();
                }
                None => self.message = "Already at oldest change".into(),
            },
            "redo" => match self.buffer.redo(prev_row, prev_col) {
                Some((nr, nc)) => {
                    self.modal.row = nr;
                    self.modal.col = nc;
                    self.message = "redone".into();
                }
                None => self.message = "Already at newest change".into(),
            },
            "search" => {
                let query = slot_str(f, 1).unwrap_or_default();
                self.buffer.set_search(&query);
                if query.is_empty() {
                    self.message.clear();
                } else if let Some((r, c, idx, total)) =
                    self.buffer.next_search_hit(prev_row, prev_col, true)
                {
                    self.modal.row = r;
                    self.modal.col = c;
                    self.message = format!("/{query} [{idx}/{total}]");
                } else {
                    self.message = format!("E486: Pattern not found: {query}");
                }
            }
            "search_next" => {
                let forward = slot_bool(f, 9).unwrap_or(true);
                if self.buffer.search_query.is_empty() {
                    self.message = "E35: No previous search pattern".into();
                } else if let Some((r, c, idx, total)) =
                    self.buffer.next_search_hit(prev_row, prev_col, forward)
                {
                    self.modal.row = r;
                    self.modal.col = c;
                    let q = &self.buffer.search_query;
                    self.message = format!("/{q} [{idx}/{total}]");
                } else {
                    let q = &self.buffer.search_query;
                    self.message = format!("E486: Pattern not found: {q}");
                }
            }
            "ex_command" => {
                let cmd = slot_str(f, 1).unwrap_or_default();
                self.execute_ex_command(cmd.trim());
            }
            _ => {}
        }
    }

    fn execute_ex_command(&mut self, cmd: &str) {
        if cmd.is_empty() {
            return;
        }
        if let Ok(line_num) = cmd.parse::<usize>() {
            let target = line_num
                .saturating_sub(1)
                .min(self.buffer.lines.len().saturating_sub(1));
            self.modal.row = target;
            self.modal.col = 0;
            self.message = format!("line {}", target + 1);
            return;
        }
        let mut parts = cmd.splitn(2, char::is_whitespace);
        let verb = parts.next().unwrap_or("");
        let arg = parts.next().map(str::trim).filter(|s| !s.is_empty());

        match verb {
            "w" | "write" => {
                let target = arg.map(PathBuf::from);
                match self.buffer.save(target.as_deref()) {
                    Ok(msg) => self.message = msg,
                    Err(err) => self.message = err,
                }
            }
            "q" | "quit" => {
                if self.buffer.dirty {
                    self.message = "E37: No write since last change (add ! to override)".into();
                } else {
                    self.quit_requested = true;
                }
            }
            "q!" | "quit!" => {
                self.quit_requested = true;
            }
            "wq" | "x" => {
                let target = arg.map(PathBuf::from);
                match self.buffer.save(target.as_deref()) {
                    Ok(msg) => {
                        self.message = msg;
                        self.quit_requested = true;
                    }
                    Err(err) => self.message = err,
                }
            }
            "e" | "edit" => {
                let Some(path_str) = arg else {
                    self.message = "E32: No file name".into();
                    return;
                };
                if self.buffer.dirty {
                    self.message = "E37: No write since last change".into();
                    return;
                }
                match Buffer::open_file(Path::new(path_str)) {
                    Ok(buf) => {
                        self.message = format!("\"{path_str}\" {}L", buf.lines.len());
                        self.buffer = buf;
                        self.modal.row = 0;
                        self.modal.col = 0;
                        self.top_row = 0;
                    }
                    Err(err) => self.message = err,
                }
            }
            "noh" | "nohlsearch" => {
                self.buffer.set_search("");
                self.message.clear();
            }
            other => {
                self.message = format!("E492: Not an editor command: {other}");
            }
        }
    }

    fn ensure_cursor_visible(&mut self) {
        let rows = self.text_rows();
        if self.modal.row < self.top_row {
            self.top_row = self.modal.row;
        } else if self.modal.row >= self.top_row + rows {
            self.top_row = self.modal.row + 1 - rows;
        }
    }

    fn visual_bounds(&self) -> Option<(usize, usize, usize, usize, bool)> {
        if self.modal.mode != "visual" && self.modal.mode != "visual_line" {
            return None;
        }
        let linewise = self.modal.mode == "visual_line";
        let (r1, c1, r2, c2) = if self.modal.anchor_row < self.modal.row
            || (self.modal.anchor_row == self.modal.row && self.modal.anchor_col <= self.modal.col)
        {
            (
                self.modal.anchor_row,
                self.modal.anchor_col,
                self.modal.row,
                self.modal.col,
            )
        } else {
            (
                self.modal.row,
                self.modal.col,
                self.modal.anchor_row,
                self.modal.anchor_col,
            )
        };
        Some((r1, c1, r2, c2, linewise))
    }

    fn cell_style(&self, row: usize, col: usize) -> &'static str {
        if row == self.modal.row && col == self.modal.col && !self.modal.help {
            return "cursor";
        }
        if let Some((sr, sc, er, ec, linewise)) = self.visual_bounds() {
            let inside = if linewise {
                row >= sr && row <= er
            } else if sr == er {
                row == sr && col >= sc && col <= ec
            } else if row == sr {
                col >= sc
            } else if row == er {
                col <= ec
            } else {
                row > sr && row < er
            };
            if inside {
                return "visual";
            }
        }
        if self
            .buffer
            .search_hits
            .iter()
            .any(|h| h.row == row && col >= h.start && col < h.end)
        {
            return "search";
        }
        "normal"
    }

    /// Build the closed-variant viewport `Frame` shape for `apps/vim/terminal.contract`.
    pub fn build_frame(&self) -> Value {
        let rows = self.text_rows();
        let gw = self.gutter_width();
        let text_cols = self.view_cols.saturating_sub(gw).max(1);
        let digits = gw - 1;

        let mut line_vals = Vec::with_capacity(rows);
        for v in 0..rows {
            let doc_row = self.top_row + v;
            let row_id = format!("r{v}");
            if doc_row < self.buffer.lines.len() {
                let gutter = format!("{:>digits$} ", doc_row + 1);
                let line = &self.buffer.lines[doc_row];
                let chars: Vec<char> = line.chars().take(text_cols).collect();
                let mut spans: Vec<Value> = Vec::new();
                if chars.is_empty() {
                    let kind =
                        if doc_row == self.modal.row && self.modal.col == 0 && !self.modal.help {
                            "cursor"
                        } else if self
                            .visual_bounds()
                            .is_some_and(|(sr, _, er, _, lw)| lw && doc_row >= sr && doc_row <= er)
                        {
                            "visual"
                        } else {
                            "normal"
                        };
                    spans.push(span_val("0", kind, " "));
                } else {
                    let mut cur_kind = self.cell_style(doc_row, 0);
                    let mut buf = String::new();
                    let mut span_idx = 0usize;
                    for (ci, &ch) in chars.iter().enumerate() {
                        let k = self.cell_style(doc_row, ci);
                        if k != cur_kind && !buf.is_empty() {
                            let sid = span_idx.to_string();
                            spans.push(span_val(&sid, cur_kind, &buf));
                            span_idx += 1;
                            buf.clear();
                            cur_kind = k;
                        }
                        buf.push(ch);
                    }
                    if !buf.is_empty() {
                        let sid = span_idx.to_string();
                        spans.push(span_val(&sid, cur_kind, &buf));
                        span_idx += 1;
                    }
                    if self.modal.mode == "insert"
                        && doc_row == self.modal.row
                        && self.modal.col >= chars.len()
                        && !self.modal.help
                    {
                        let sid = span_idx.to_string();
                        spans.push(span_val(&sid, "cursor", " "));
                    }
                }
                line_vals.push(Value::Record(Items::from(vec![
                    Value::str(&row_id),
                    Value::str(&gutter),
                    Value::Bool(false),
                    Value::Bool(doc_row == self.modal.row),
                    Value::List(Items::from(spans)),
                ])));
            } else {
                let gutter = format!("{:>digits$} ", "~");
                line_vals.push(Value::Record(Items::from(vec![
                    Value::str(&row_id),
                    Value::str(&gutter),
                    Value::Bool(true),
                    Value::Bool(false),
                    Value::List(Items::from(Vec::new())),
                ])));
            }
        }

        let mode_label = match self.modal.mode.as_str() {
            "insert" => "INSERT",
            "visual" => "VISUAL",
            "visual_line" => "V-LINE",
            "command" => "COMMAND",
            "search" => "SEARCH",
            _ => "NORMAL",
        };
        let file_label = match &self.buffer.path {
            Some(p) => p.display().to_string(),
            None => "[No Name]".into(),
        };
        let pos_label = format!(
            "{}:{} ({}/{})",
            self.modal.row + 1,
            self.modal.col + 1,
            self.modal.row + 1,
            self.buffer.lines.len()
        );
        let pending = format!("{}{}", self.modal.count, self.modal.pending);
        let cmdline = match self.modal.mode.as_str() {
            "command" => format!(":{}", self.modal.cmd),
            "search" => format!("/{}", self.modal.cmd),
            _ => self.message.clone(),
        };

        Value::Record(Items::from(vec![
            Value::str(mode_label),
            Value::str(&file_label),
            Value::Bool(self.buffer.dirty),
            Value::str(&pos_label),
            Value::str(&pending),
            Value::str(&cmdline),
            Value::Bool(self.modal.help),
            Value::List(Items::from(line_vals)),
        ]))
    }

    fn process_key_with_prev(&mut self, chord: &str, prev_row: usize, prev_col: usize) {
        let line_text = self.buffer.line(prev_row).to_string();
        let line_count = self.buffer.lines.len();
        let text_rows = self.text_rows();
        let args = [
            self.modal.to_value(),
            Value::str(chord),
            Value::str(&line_text),
            Value::Number(line_count as f64),
            Value::Number(text_rows as f64),
        ];

        match self.reducer.call("step", &args, Some(&self.signature)) {
            Ok(Value::Record(fields)) if fields.len() >= 3 => {
                if let Some(next_state) = ModalState::from_value(&fields[0]) {
                    self.modal = next_state;
                }
                if let Some(msg) = slot_str(&fields, 2) {
                    if !msg.is_empty() {
                        self.message = msg;
                    }
                }
                if let Value::List(intents) = &fields[1] {
                    for intent in intents.iter() {
                        self.apply_intent_with_prev(intent, prev_row, prev_col);
                    }
                }
            }
            Ok(_) => {
                self.js_faults += 1;
                self.message = "[js:runtime] malformed reducer reply".into();
            }
            Err(fault) => {
                self.handle_js_fault(fault);
            }
        }

        let insert_mode = self.modal.mode == "insert";
        let (r, c) = self
            .buffer
            .clamp_pos(self.modal.row, self.modal.col, insert_mode);
        self.modal.row = r;
        self.modal.col = c;
        self.ensure_cursor_visible();
    }
}

impl CallHandler for VimHost {
    fn call(&mut self, source: &str, args: &[Value]) -> Result<Value, String> {
        match source {
            "frame" => {
                if let (Some(Value::Number(w)), Some(Value::Number(h))) = (args.get(2), args.get(3))
                {
                    let cols = (*w / 8.0).round().max(10.0) as usize;
                    let rows = (*h / 16.0).round().max(4.0) as usize;
                    if cols != self.view_cols || rows != self.view_rows {
                        self.view_cols = cols;
                        self.view_rows = rows;
                        self.ensure_cursor_visible();
                    }
                }
                let seq = args
                    .first()
                    .and_then(|v| match v {
                        Value::Number(n) => Some(*n as i64),
                        _ => None,
                    })
                    .unwrap_or(0);
                let chord = args.get(1).and_then(Value::as_str).unwrap_or("");
                if seq > self.last_seq && !chord.is_empty() {
                    self.last_seq = seq;
                    let prev_row = self.modal.row;
                    let prev_col = self.modal.col;
                    self.process_key_with_prev(chord, prev_row, prev_col);
                }
                Ok(self.build_frame())
            }
            other => Err(format!("unknown vim source `{other}`")),
        }
    }

    fn cursor_override(&self) -> Option<(usize, usize)> {
        if self.modal.help {
            return None;
        }
        if self.modal.mode == "command" || self.modal.mode == "search" {
            let col = (1 + self.modal.cmd.chars().count()).min(self.view_cols.saturating_sub(1));
            let row = self.view_rows.saturating_sub(1);
            return Some((col, row));
        }
        let gw = self.gutter_width();
        let vrow = self.modal.row.saturating_sub(self.top_row);
        let col = (gw + self.modal.col).min(self.view_cols.saturating_sub(1));
        Some((col, vrow.min(self.text_rows().saturating_sub(1))))
    }

    fn should_quit(&self) -> bool {
        self.quit_requested
    }

    fn on_resize(&mut self, cols: usize, rows: usize) {
        self.view_cols = cols.max(10);
        self.view_rows = rows.max(4);
        self.ensure_cursor_visible();
    }
}

fn span_val(id: &str, kind: &str, text: &str) -> Value {
    Value::Record(Items::from(vec![
        Value::str(id),
        Value::str(kind),
        Value::str(text),
    ]))
}

fn slot_str(fields: &Items, idx: usize) -> Option<String> {
    fields.get(idx).and_then(Value::as_str).map(str::to_owned)
}

fn slot_usize(fields: &Items, idx: usize) -> Option<usize> {
    match fields.get(idx) {
        Some(Value::Number(n)) if *n >= 0.0 => Some(*n as usize),
        _ => None,
    }
}

fn slot_bool(fields: &Items, idx: usize) -> Option<bool> {
    match fields.get(idx) {
        Some(Value::Bool(b)) => Some(*b),
        _ => None,
    }
}
