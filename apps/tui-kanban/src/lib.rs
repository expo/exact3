//! Interactive multi-column Kanban board over Exact 3's terminal host.
//!
//! Authoritative board state lives in [`Kanban`]: three card columns, the
//! active column, the selected card, a priority filter, an undo history, and
//! JSON persistence. `terminal.contract` keeps dialog drafts, the search text,
//! and action plumbing; every board mutation flows through the `board`
//! resource as a `(seq, kind, args...)` dispatch so Rust applies each action
//! exactly once.

use exact_plan::Value;
use exact_terminal::CallHandler;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Build-time generated product links for `apps/tui-kanban/terminal.contract`.
pub mod terminal_links {
    include!(concat!(env!("OUT_DIR"), "/terminal_links.rs"));
}

/// Path to `apps/tui-kanban/terminal.contract`.
pub fn terminal_contract_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("terminal.contract")
}

/// Column indexes shared with `terminal.contract` (`goCol("0" | "1" | "2")`).
pub const COL_TODO: usize = 0;
pub const COL_DOING: usize = 1;
pub const COL_DONE: usize = 2;

/// A single card on the board.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub id: String,
    pub title: String,
    pub tag: String,
    pub priority: String,
    pub desc: String,
}

impl Card {
    fn of(id: &str, title: &str, tag: &str, priority: &str, desc: &str) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            tag: tag.into(),
            priority: priority.into(),
            desc: desc.into(),
        }
    }
}

/// On-disk board file: one card list per column.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct BoardFile {
    #[serde(default)]
    todo: Vec<Card>,
    #[serde(default)]
    doing: Vec<Card>,
    #[serde(default)]
    done: Vec<Card>,
}

/// Snapshot pushed before every board mutation for `u` undo.
#[derive(Clone, Debug)]
struct UndoSnap {
    columns: [Vec<Card>; 3],
    active: usize,
    sel_id: String,
}

/// Normalize a priority label; anything unknown becomes `Medium`.
fn norm_priority(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "high" => "High".into(),
        "medium" => "Medium".into(),
        "low" => "Low".into(),
        _ => "Medium".into(),
    }
}

/// Starter cards shown when booting without a file or on a new path.
fn starter_columns() -> [Vec<Card>; 3] {
    [
        vec![
            Card::of("c1", "Ship alpha", "release", "High", "Cut the first build"),
            Card::of(
                "c2",
                "Draft help text",
                "docs",
                "Medium",
                "Document every shortcut",
            ),
            Card::of("c3", "Tidy backlog", "chore", "Low", "Archive stale cards"),
        ],
        vec![
            Card::of(
                "c4",
                "Board filters",
                "feature",
                "High",
                "Priority and search filters",
            ),
            Card::of(
                "c5",
                "Undo history",
                "feature",
                "Medium",
                "Restore after mistakes",
            ),
        ],
        vec![Card::of(
            "c6",
            "Boot screen",
            "ui",
            "Medium",
            "Three columns render",
        )],
    ]
}

/// Content fingerprint of the backing file on disk for conflict detection.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DiskStamp {
    Missing,
    Present { len: u64, hash_a: u64, hash_b: u64 },
}

impl DiskStamp {
    fn from_bytes(bytes: &[u8]) -> Self {
        let mut a: u64 = 0xcbf2_9ce4_8422_2325;
        let mut b: u64 = 0x8422_2325_cbf2_9ce4;
        for &byte in bytes {
            a ^= u64::from(byte);
            a = a.wrapping_mul(0x0000_0100_0000_01b3);
            b ^= u64::from(byte).wrapping_add(0x9e);
            b = b.wrapping_mul(0x0000_0100_0000_0163);
        }
        Self::Present {
            len: bytes.len() as u64,
            hash_a: a,
            hash_b: b,
        }
    }

    fn probe(path: &Path) -> Result<Self, std::io::Error> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(Self::from_bytes(&bytes)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::Missing),
            Err(err) => Err(err),
        }
    }
}

/// Write `bytes` atomically to `path` via a sibling temporary file + rename.
fn write_atomic(path: &Path, bytes: &[u8], seq: u64) -> Result<(), String> {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "board.json".into());
    let tmp_name = if seq == 0 {
        format!("{file_name}.tmp.{}", std::process::id())
    } else {
        format!("{file_name}.tmp.{}.{seq}", std::process::id())
    };
    let tmp_path = path.with_file_name(tmp_name);
    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("save failed ({err})"));
    }
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("save failed ({err})"));
    }
    Ok(())
}

/// Extract trailing ASCII digits from a card id, if any.
fn trailing_id_number(id: &str) -> Option<u64> {
    let trailing: String = id
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    if trailing.is_empty() {
        return None;
    }
    trailing.parse::<u64>().ok()
}

/// Authoritative Kanban board answering `board(seq, kind, a1..a5, search)`.
pub struct Kanban {
    columns: [Vec<Card>; 3],
    active: usize,
    sel_id: String,
    filter: String,
    dirty: bool,
    file: Option<PathBuf>,
    status: String,
    load_error: Option<String>,
    save_error: Option<String>,
    read_only_recovery: bool,
    last_disk_stamp: Option<DiskStamp>,
    write_seq: u64,
    undo: Vec<UndoSnap>,
    next_id: u64,
    last_seq: i64,
}

impl Kanban {
    /// Demo board with starter cards and no backing file.
    pub fn new_demo() -> Self {
        let mut board = Self::from_columns(starter_columns(), None);
        board.status = "demo board — no file".into();
        board
    }

    /// Open the board backed by `file`: load it when it exists and parses,
    /// start from starter cards ONLY when `ErrorKind::NotFound`, and enter
    /// read-only recovery (refusing automatic writes) on any read or parse error.
    pub fn open(file: Option<PathBuf>) -> Self {
        let Some(path) = file else {
            return Self::new_demo();
        };
        match std::fs::read(&path) {
            Ok(bytes) => {
                let stamp = DiskStamp::from_bytes(&bytes);
                let parsed = std::str::from_utf8(&bytes)
                    .map_err(|e| format!("invalid UTF-8: {e}"))
                    .and_then(|text| {
                        serde_json::from_str::<BoardFile>(text)
                            .map_err(|e| format!("invalid JSON: {e}"))
                    });
                match parsed {
                    Ok(loaded) => {
                        let mut board = Self::from_columns(
                            [loaded.todo, loaded.doing, loaded.done],
                            Some(path.clone()),
                        );
                        board.last_disk_stamp = Some(stamp);
                        board.status = format!("loaded {}", path.display());
                        board
                    }
                    Err(err) => {
                        let mut board = Self::from_columns(
                            [Vec::new(), Vec::new(), Vec::new()],
                            Some(path.clone()),
                        );
                        board.read_only_recovery = true;
                        board.last_disk_stamp = Some(stamp);
                        board.load_error = Some(format!(
                            "Read-only recovery: failed to load {} ({err}) — writes disabled",
                            path.display()
                        ));
                        board
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let mut board = Self::from_columns(starter_columns(), Some(path.clone()));
                board.last_disk_stamp = Some(DiskStamp::Missing);
                board.status = format!("new board — {}", path.display());
                board
            }
            Err(err) => {
                let mut board =
                    Self::from_columns([Vec::new(), Vec::new(), Vec::new()], Some(path.clone()));
                board.read_only_recovery = true;
                board.load_error = Some(format!(
                    "Read-only recovery: cannot read {} ({err}) — writes disabled",
                    path.display()
                ));
                board
            }
        }
    }

    fn from_columns(mut columns: [Vec<Card>; 3], file: Option<PathBuf>) -> Self {
        // Normalize priorities and compute a safe starting next_id without overflow.
        let mut next_id = 1u64;
        let mut existing: HashSet<String> = HashSet::new();
        for col in &mut columns {
            for card in col.iter_mut() {
                card.priority = norm_priority(&card.priority);
                if !card.id.trim().is_empty() {
                    if let Some(n) = trailing_id_number(&card.id) {
                        next_id = next_id.max(n.saturating_add(1));
                    }
                }
            }
        }
        // Validate and deduplicate empty or duplicate card IDs.
        for col in &mut columns {
            for card in col.iter_mut() {
                let trimmed = card.id.trim();
                if trimmed.is_empty() || existing.contains(trimmed) {
                    let mut candidate = next_id.max(1);
                    loop {
                        let id = format!("c{candidate}");
                        if !existing.contains(&id) {
                            card.id = id.clone();
                            existing.insert(id);
                            next_id = if candidate == u64::MAX {
                                1
                            } else {
                                candidate + 1
                            };
                            break;
                        }
                        candidate = if candidate == u64::MAX {
                            1
                        } else {
                            candidate + 1
                        };
                    }
                } else {
                    if trimmed != card.id {
                        card.id = trimmed.to_string();
                    }
                    existing.insert(card.id.clone());
                }
            }
        }
        let mut board = Self {
            columns,
            active: COL_TODO,
            sel_id: String::new(),
            filter: "All".into(),
            dirty: false,
            file,
            status: String::new(),
            load_error: None,
            save_error: None,
            read_only_recovery: false,
            last_disk_stamp: None,
            write_seq: 0,
            undo: Vec::new(),
            next_id,
            last_seq: 0,
        };
        board.fix_selection("");
        board
    }

    /// Active column index (0 = Todo, 1 = Doing, 2 = Done).
    pub fn active_col(&self) -> usize {
        self.active
    }

    /// Selected card id (`""` when the visible column is empty).
    pub fn selected_id(&self) -> &str {
        &self.sel_id
    }

    /// Card counts per column, unfiltered.
    pub fn counts(&self) -> [usize; 3] {
        [
            self.columns[0].len(),
            self.columns[1].len(),
            self.columns[2].len(),
        ]
    }

    /// Titles of the visible (filtered) cards in `col`.
    pub fn titles(&self, col: usize, search: &str) -> Vec<String> {
        self.visible(col, search)
            .iter()
            .map(|c| c.title.clone())
            .collect()
    }

    /// Active priority filter (`All`, `High`, `Medium`, or `Low`).
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// Whether the board holds changes not yet written to disk.
    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// Load error message when the backing file could not be read or parsed.
    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    /// Whether the board is in read-only recovery mode and refuses writes.
    pub fn is_read_only_recovery(&self) -> bool {
        self.read_only_recovery
    }

    /// Current prominent error message (save/conflict error or load error).
    pub fn error(&self) -> &str {
        self.save_error
            .as_deref()
            .or(self.load_error.as_deref())
            .unwrap_or("")
    }

    /// Current status line text.
    pub fn status(&self) -> &str {
        &self.status
    }

    /// Undo depth (number of mutations available to undo).
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    fn id_exists(&self, id: &str) -> bool {
        self.columns
            .iter()
            .any(|col| col.iter().any(|c| c.id == id))
    }

    fn alloc_id(&mut self) -> String {
        let mut candidate = self.next_id.max(1);
        loop {
            let id = format!("c{candidate}");
            if !self.id_exists(&id) {
                self.next_id = if candidate == u64::MAX {
                    1
                } else {
                    candidate + 1
                };
                return id;
            }
            candidate = if candidate == u64::MAX {
                1
            } else {
                candidate + 1
            };
        }
    }

    fn card_matches(card: &Card, filter: &str, needle: &str) -> bool {
        if filter != "All" && card.priority != filter {
            return false;
        }
        if needle.is_empty() {
            return true;
        }
        let hay = format!("{} {}", card.title, card.tag).to_ascii_lowercase();
        hay.contains(needle)
    }

    fn visible(&self, col: usize, search: &str) -> Vec<&Card> {
        let needle = search.trim().to_ascii_lowercase();
        self.columns[col]
            .iter()
            .filter(|c| Self::card_matches(c, &self.filter, &needle))
            .collect()
    }

    fn is_card_visible(&self, id: &str, search: &str) -> bool {
        let needle = search.trim().to_ascii_lowercase();
        self.find_card(id).is_some_and(|(col, pos)| {
            Self::card_matches(&self.columns[col][pos], &self.filter, &needle)
        })
    }

    fn find_card(&self, id: &str) -> Option<(usize, usize)> {
        for (col, cards) in self.columns.iter().enumerate() {
            if let Some(pos) = cards.iter().position(|c| c.id == id) {
                return Some((col, pos));
            }
        }
        None
    }

    /// Keep `sel_id` on a visible card of the active column under `filter` + `search`.
    fn fix_selection(&mut self, search: &str) {
        let visible_here = self.visible(self.active, search);
        if visible_here.iter().any(|c| c.id == self.sel_id) {
            return;
        }
        self.sel_id = visible_here
            .first()
            .map(|c| c.id.clone())
            .unwrap_or_default();
    }

    fn select_first_visible(&mut self, search: &str) {
        let visible_here = self.visible(self.active, search);
        self.sel_id = visible_here
            .first()
            .map(|c| c.id.clone())
            .unwrap_or_default();
    }

    fn push_undo(&mut self) {
        self.undo.push(UndoSnap {
            columns: self.columns.clone(),
            active: self.active,
            sel_id: self.sel_id.clone(),
        });
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
    }

    /// Write the board to its file atomically when one is set and safe.
    /// Refuses writes in read-only recovery mode or when the file on disk was
    /// modified externally since the last load/save.
    fn persist(&mut self) {
        let Some(path) = self.file.clone() else {
            self.dirty = true;
            return;
        };
        if self.read_only_recovery {
            self.dirty = true;
            let reason = self.load_error.as_deref().unwrap_or("board failed to load");
            self.save_error = Some(format!("Save blocked (read-only) — {reason}"));
            return;
        }
        if let Some(expected) = &self.last_disk_stamp {
            match DiskStamp::probe(&path) {
                Ok(actual) if actual != *expected => {
                    self.dirty = true;
                    let msg = "File modified externally — reload or save aborted".to_string();
                    self.save_error = Some(msg.clone());
                    self.status = msg;
                    return;
                }
                Ok(_) => {}
                Err(err) => {
                    self.dirty = true;
                    let msg = format!("Save aborted: cannot verify disk file ({err})");
                    self.save_error = Some(msg.clone());
                    self.status = msg;
                    return;
                }
            }
        }
        let file = BoardFile {
            todo: self.columns[0].clone(),
            doing: self.columns[1].clone(),
            done: self.columns[2].clone(),
        };
        let text = match serde_json::to_string_pretty(&file) {
            Ok(t) => t,
            Err(e) => {
                self.dirty = true;
                let msg = format!("encode failed ({e})");
                self.save_error = Some(msg.clone());
                self.status = msg;
                return;
            }
        };
        let seq = self.write_seq;
        self.write_seq = self.write_seq.wrapping_add(1);
        match write_atomic(&path, text.as_bytes(), seq) {
            Ok(()) => {
                self.dirty = false;
                self.save_error = None;
                self.last_disk_stamp = Some(DiskStamp::from_bytes(text.as_bytes()));
            }
            Err(msg) => {
                self.dirty = true;
                self.save_error = Some(msg.clone());
                self.status = msg;
            }
        }
    }

    fn apply(
        &mut self,
        kind: &str,
        a1: &str,
        a2: &str,
        a3: &str,
        a4: &str,
        a5: &str,
        search: &str,
    ) {
        self.fix_selection(search);
        match kind {
            "col" => {
                if let Ok(i) = a1.parse::<usize>() {
                    if i < 3 {
                        self.active = i;
                        self.select_first_visible(search);
                    }
                }
            }
            "col-prev" => {
                self.active = (self.active + 2) % 3;
                self.select_first_visible(search);
            }
            "col-next" => {
                self.active = (self.active + 1) % 3;
                self.select_first_visible(search);
            }
            "sel-up" => {
                let ids: Vec<String> = self
                    .visible(self.active, search)
                    .iter()
                    .map(|c| c.id.clone())
                    .collect();
                if let Some(pos) = ids.iter().position(|id| *id == self.sel_id) {
                    if pos > 0 {
                        self.sel_id = ids[pos - 1].clone();
                    }
                }
            }
            "sel-down" => {
                let ids: Vec<String> = self
                    .visible(self.active, search)
                    .iter()
                    .map(|c| c.id.clone())
                    .collect();
                if let Some(pos) = ids.iter().position(|id| *id == self.sel_id) {
                    if pos + 1 < ids.len() {
                        self.sel_id = ids[pos + 1].clone();
                    }
                } else if !ids.is_empty() {
                    self.sel_id = ids[0].clone();
                }
            }
            "select" => {
                if self.is_card_visible(a1, search) {
                    if let Some((col, _)) = self.find_card(a1) {
                        self.active = col;
                        self.sel_id = a1.into();
                    }
                }
            }
            "move-left" => {
                let id = self.sel_id.clone();
                if id.is_empty() || !self.is_card_visible(&id, search) {
                    self.status = format!("no visible card in {}", Self::col_name(self.active));
                    return;
                }
                if self.active > 0 {
                    if let Some((col, pos)) = self.find_card(&id) {
                        if col == self.active {
                            self.push_undo();
                            let card = self.columns[col].remove(pos);
                            self.columns[col - 1].push(card);
                            self.active = col - 1;
                            self.fix_selection(search);
                            self.status = format!("moved to {}", Self::col_name(self.active));
                            self.persist();
                        }
                    }
                }
            }
            "move-right" => {
                let id = self.sel_id.clone();
                if id.is_empty() || !self.is_card_visible(&id, search) {
                    self.status = format!("no visible card in {}", Self::col_name(self.active));
                    return;
                }
                if self.active < 2 {
                    if let Some((col, pos)) = self.find_card(&id) {
                        if col == self.active {
                            self.push_undo();
                            let card = self.columns[col].remove(pos);
                            self.columns[col + 1].push(card);
                            self.active = col + 1;
                            self.fix_selection(search);
                            self.status = format!("moved to {}", Self::col_name(self.active));
                            self.persist();
                        }
                    }
                }
            }
            "noop-empty" => {
                let verb = if a1.is_empty() { "select" } else { a1 };
                self.status = format!(
                    "no visible card to {verb} in {}",
                    Self::col_name(self.active)
                );
            }
            "save" => {
                let title = a2.trim();
                if title.is_empty() {
                    self.status = "title required".into();
                    return;
                }
                let tag = a3.trim().to_string();
                let priority = norm_priority(a4);
                let desc = a5.trim().to_string();
                if a1.is_empty() {
                    self.push_undo();
                    let id = self.alloc_id();
                    self.columns[COL_TODO].push(Card {
                        id: id.clone(),
                        title: title.into(),
                        tag,
                        priority,
                        desc,
                    });
                    self.active = COL_TODO;
                    self.sel_id = id.clone();
                    let hidden = !self.is_card_visible(&id, search);
                    self.fix_selection(search);
                    self.status = if hidden {
                        "card added (hidden by filter)".into()
                    } else {
                        "card added".into()
                    };
                    self.persist();
                } else if !self.is_card_visible(a1, search) {
                    self.status = "cannot edit hidden card".into();
                } else if let Some((col, pos)) = self.find_card(a1) {
                    self.push_undo();
                    let card = &mut self.columns[col][pos];
                    card.title = title.into();
                    card.tag = tag;
                    card.priority = priority;
                    card.desc = desc;
                    self.active = col;
                    self.sel_id = a1.into();
                    self.fix_selection(search);
                    self.status = "card updated".into();
                    self.persist();
                }
            }
            "delete" => {
                let id = if a1.is_empty() {
                    self.sel_id.clone()
                } else {
                    a1.into()
                };
                if id.is_empty() || !self.is_card_visible(&id, search) {
                    self.status = format!(
                        "no visible card to delete in {}",
                        Self::col_name(self.active)
                    );
                    return;
                }
                if let Some((col, pos)) = self.find_card(&id) {
                    self.push_undo();
                    self.columns[col].remove(pos);
                    if self.active == col {
                        self.select_first_visible(search);
                    } else {
                        self.fix_selection(search);
                    }
                    self.status = "card deleted".into();
                    self.persist();
                }
            }
            "undo" => {
                if let Some(snap) = self.undo.pop() {
                    self.columns = snap.columns;
                    self.active = snap.active;
                    self.sel_id = snap.sel_id;
                    self.fix_selection(search);
                    self.status = "undone".into();
                    self.persist();
                } else {
                    self.status = "nothing to undo".into();
                }
            }
            "filter" => {
                self.filter = match self.filter.as_str() {
                    "All" => "High",
                    "High" => "Medium",
                    "Medium" => "Low",
                    _ => "All",
                }
                .into();
                self.fix_selection(search);
            }
            _ => {}
        }
    }

    fn col_name(col: usize) -> &'static str {
        match col {
            COL_TODO => "Todo",
            COL_DOING => "Doing",
            _ => "Done",
        }
    }

    fn card_value(card: &Card, sel: bool) -> Value {
        Value::record(vec![
            Value::str(&card.id),
            Value::str(&card.title),
            Value::str(&card.tag),
            Value::str(&card.priority),
            Value::str(&card.desc),
            Value::Bool(sel),
        ])
    }

    /// Build the `Board` shape in `terminal.contract` field order.
    fn build_board(&self, search: &str) -> Value {
        let needle = search.trim().to_ascii_lowercase();
        let selected = self
            .find_card(&self.sel_id)
            .filter(|&(col, pos)| {
                col == self.active
                    && Self::card_matches(&self.columns[col][pos], &self.filter, &needle)
            })
            .map(|(col, pos)| self.columns[col][pos].clone());
        let sel_id = selected.as_ref().map(|c| c.id.clone()).unwrap_or_default();
        let titles = ["Todo", "Doing", "Done"];
        let columns = Value::list(
            titles
                .iter()
                .enumerate()
                .map(|(col, title)| {
                    let vis = self.visible(col, search);
                    let cards = Value::list(
                        vis.iter()
                            .map(|c| Self::card_value(c, c.id == sel_id))
                            .collect(),
                    );
                    Value::record(vec![
                        Value::str(&col.to_string()),
                        Value::str(title),
                        Value::Bool(col == self.active),
                        Value::Number(self.columns[col].len() as f64),
                        Value::Number(vis.len() as f64),
                        cards,
                    ])
                })
                .collect(),
        );
        Value::record(vec![
            Value::str(
                &self
                    .file
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
            ),
            Value::Bool(self.dirty),
            Value::str(&self.status),
            Value::str(self.error()),
            Value::str(&self.filter),
            Value::str(&sel_id),
            Value::str(
                &selected
                    .as_ref()
                    .map(|c| c.title.clone())
                    .unwrap_or_default(),
            ),
            Value::str(&selected.as_ref().map(|c| c.tag.clone()).unwrap_or_default()),
            Value::str(
                &selected
                    .as_ref()
                    .map(|c| c.priority.clone())
                    .unwrap_or_default(),
            ),
            Value::str(
                &selected
                    .as_ref()
                    .map(|c| c.desc.clone())
                    .unwrap_or_default(),
            ),
            Value::Bool(selected.is_some()),
            columns,
        ])
    }
}

fn slot_str(args: &[Value], idx: usize) -> &str {
    args.get(idx).and_then(Value::as_str).unwrap_or("")
}

fn slot_seq(args: &[Value]) -> i64 {
    match args.first() {
        Some(Value::Number(n)) => *n as i64,
        _ => 0,
    }
}

impl CallHandler for Kanban {
    fn call(&mut self, source: &str, args: &[Value]) -> Result<Value, String> {
        match source {
            "board" => {
                let search = slot_str(args, 7).to_string();
                let seq = slot_seq(args);
                if seq != self.last_seq {
                    self.last_seq = seq;
                    let kind = slot_str(args, 1).to_string();
                    if !kind.is_empty() {
                        let a1 = slot_str(args, 2).to_string();
                        let a2 = slot_str(args, 3).to_string();
                        let a3 = slot_str(args, 4).to_string();
                        let a4 = slot_str(args, 5).to_string();
                        let a5 = slot_str(args, 6).to_string();
                        self.apply(&kind, &a1, &a2, &a3, &a4, &a5, &search);
                    }
                }
                self.fix_selection(&search);
                Ok(self.build_board(&search))
            }
            other => Err(format!("unknown kanban source `{other}`")),
        }
    }
}

/// Load a board file from disk (used by tests and the CLI entry point).
pub fn load_board_file(path: &Path) -> Result<BoardFilePublic, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let file: BoardFile =
        serde_json::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))?;
    Ok(BoardFilePublic {
        todo: file.todo,
        doing: file.doing,
        done: file.done,
    })
}

/// Public view of a board file for persistence tests.
#[derive(Clone, Debug)]
pub struct BoardFilePublic {
    pub todo: Vec<Card>,
    pub doing: Vec<Card>,
    pub done: Vec<Card>,
}
