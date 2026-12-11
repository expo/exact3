//! Terminal input decoding (VTE + kitty keyboard + SGR mouse + bracketed paste)
//! into canonical web `KeyboardEvent` chords and pointer events (LLP 1211 D5).

/// A key decoded from terminal bytes or supplied by headless tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    /// A printable character.
    Char(char),
    /// A named key in web `KeyboardEvent` spelling (`Enter`, `Tab`, `ArrowUp`, `Escape`, …).
    Named(&'static str),
    /// Control + lowercase ASCII letter.
    Ctrl(char),
    /// Shift+Tab.
    BackTab,
    /// Any other modified chord (`Shift+Enter`, `Alt+b`, `Control+Shift+k`).
    Chord(String),
}

impl Key {
    /// Canonical chord string matching `aria-keyshortcuts` and `key` handlers.
    pub fn chord(&self) -> String {
        match self {
            Key::Char(' ') => "Space".into(),
            Key::Char(c) if c.is_ascii_uppercase() => format!("Shift+{c}"),
            Key::Char(c) => c.to_string(),
            Key::Named(n) => (*n).to_string(),
            Key::Ctrl(c) => format!("Control+{}", c.to_ascii_lowercase()),
            Key::BackTab => "Shift+Tab".into(),
            Key::Chord(c) => c.clone(),
        }
    }

    /// Parse a chord string (`Enter`, `Control+c`, `Shift+Tab`, `a`, `A`) back to a [`Key`].
    pub fn parse(spec: &str) -> Key {
        match spec {
            "Enter" => Key::Named("Enter"),
            "Escape" | "Esc" => Key::Named("Escape"),
            "Tab" => Key::Named("Tab"),
            "Shift+Tab" | "BackTab" => Key::BackTab,
            "Backspace" => Key::Named("Backspace"),
            "Delete" => Key::Named("Delete"),
            "ArrowUp" => Key::Named("ArrowUp"),
            "ArrowDown" => Key::Named("ArrowDown"),
            "ArrowLeft" => Key::Named("ArrowLeft"),
            "ArrowRight" => Key::Named("ArrowRight"),
            "Home" => Key::Named("Home"),
            "End" => Key::Named("End"),
            "PageUp" => Key::Named("PageUp"),
            "PageDown" => Key::Named("PageDown"),
            "Space" => Key::Char(' '),
            s => {
                if let Some(rest) = s
                    .strip_prefix("Control+")
                    .or_else(|| s.strip_prefix("Ctrl+"))
                {
                    let mut chars = rest.chars();
                    if let (Some(c), None) = (chars.next(), chars.next()) {
                        return Key::Ctrl(c.to_ascii_lowercase());
                    }
                }
                let mut chars = s.chars();
                if let (Some(c), None) = (chars.next(), chars.next()) {
                    Key::Char(c)
                } else {
                    Key::Chord(s.to_string())
                }
            }
        }
    }
}

/// Mouse event decoded from SGR 1006 sequences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    Down,
    Up,
    Move,
    WheelUp,
    WheelDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEvent {
    pub col: i32,
    pub row: i32,
    pub kind: MouseKind,
}

/// Decoded terminal input item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermInput {
    Key(Key),
    Mouse(MouseEvent),
    Paste(String),
    CursorPos { row: usize, col: usize },
}

/// Maximum buffered bytes for one bracketed paste payload.
const MAX_PASTE_BYTES: usize = 1024 * 1024;

/// Incremental VTE byte-stream decoder producing [`TermInput`] events.
pub struct Decoder {
    parser: vte::Parser,
    state: State,
    pending_escape: bool,
}

#[derive(Default)]
struct State {
    out: Vec<TermInput>,
    pasting: bool,
    paste_buf: String,
    ss3: bool,
    expect_cursor_pos: bool,
}

impl State {
    fn push_paste(&mut self, c: char) {
        if self.paste_buf.len() + c.len_utf8() <= MAX_PASTE_BYTES {
            self.paste_buf.push(c);
        }
    }
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub fn new() -> Self {
        Self {
            parser: vte::Parser::new(),
            state: State::default(),
            pending_escape: false,
        }
    }

    /// Record whether an `ESC[6n` cursor-position query is currently awaiting a reply.
    /// When `false`, `CSI 1;<mods>R` is decoded as modified `F3` rather than `CursorPos`.
    pub fn set_expect_cursor_pos(&mut self, expect: bool) {
        self.state.expect_cursor_pos = expect;
    }

    /// Whether a trailing `0x1b` byte is waiting for a short disambiguation timeout
    /// before being emitted as a standalone `Escape` key.
    pub fn has_pending_escape(&self) -> bool {
        self.pending_escape
    }

    /// Whether the input decoder is mid-escape, mid-SS3, or mid-bracketed-paste
    /// (used to defer live-reload swaps until the interaction completes, LLP 1211.003).
    pub fn is_in_interaction(&self) -> bool {
        self.pending_escape || self.state.pasting || self.state.ss3
    }

    /// Flush a pending trailing `0x1b` as a standalone `Escape` key after the
    /// disambiguation timeout elapses with no following bytes.
    pub fn flush_escape(&mut self) -> Option<TermInput> {
        if self.pending_escape {
            self.pending_escape = false;
            if !self.state.pasting {
                return Some(TermInput::Key(Key::Named("Escape")));
            }
        }
        None
    }

    /// Feed raw bytes read from stdin and return all decoded events.
    /// A trailing `0x1b` is held in `pending_escape` until either more bytes arrive
    /// (completing a CSI/OSC/SS3/Alt sequence) or [`Self::flush_escape`] fires.
    /// `0x7f` (DEL, sent by macOS/xterm for Backspace) is handled explicitly because
    /// `vte::Parser` ignores `0x7f`.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<TermInput> {
        if bytes.is_empty() {
            return Vec::new();
        }
        self.state.out.clear();
        let mut owned = Vec::new();
        let buf: &[u8] = if self.pending_escape {
            self.pending_escape = false;
            owned.reserve(bytes.len() + 1);
            owned.push(0x1b);
            owned.extend_from_slice(bytes);
            &owned
        } else {
            bytes
        };

        let mut work = buf;
        let mut trailing_escapes = 0usize;
        if work.last() == Some(&0x1b) {
            self.pending_escape = true;
            work = &work[..work.len() - 1];
            while work.last() == Some(&0x1b) {
                work = &work[..work.len() - 1];
                trailing_escapes += 1;
            }
        }

        let mut start = 0;
        let mut i = 0;
        while i < work.len() {
            let b = work[i];
            if b == 0x7f {
                if start < i {
                    self.parser.advance(&mut self.state, &work[start..i]);
                }
                if !self.state.pasting {
                    self.state.out.push(TermInput::Key(Key::Named("Backspace")));
                }
                start = i + 1;
            } else if b == 0x1b && work.get(i + 1) == Some(&0x1b) {
                if start < i {
                    self.parser.advance(&mut self.state, &work[start..i]);
                }
                if !self.state.pasting {
                    self.state.out.push(TermInput::Key(Key::Named("Escape")));
                }
                start = i + 1;
            } else if b == 0x1b && matches!(work.get(i + 1), Some(b'\r' | b'\n')) {
                if start < i {
                    self.parser.advance(&mut self.state, &work[start..i]);
                }
                if self.state.pasting {
                    self.state.push_paste('\n');
                } else {
                    self.state
                        .out
                        .push(TermInput::Key(Key::Chord("Alt+Enter".into())));
                }
                i += 1;
                start = i + 1;
            }
            i += 1;
        }
        if start < work.len() {
            self.parser.advance(&mut self.state, &work[start..]);
        }
        if !self.state.pasting {
            for _ in 0..trailing_escapes {
                self.state.out.push(TermInput::Key(Key::Named("Escape")));
            }
        }
        std::mem::take(&mut self.state.out)
    }
}

fn format_modified(base: &str, mods: u16) -> Key {
    if mods <= 1 {
        return Key::parse(base);
    }
    // Strip CapsLock (64) and NumLock (128) lock bits from kitty keyboard modifiers.
    let m = (mods - 1) & 0x3f;
    if m == 0 {
        return Key::parse(base);
    }
    let shift = m & 1 != 0;
    let alt = m & 2 != 0;
    let ctrl = m & 4 != 0;
    if base == "Tab" && shift && !alt && !ctrl {
        return Key::BackTab;
    }
    if ctrl && !alt && !shift && base.len() == 1 {
        if let Some(c) = base.chars().next() {
            return Key::Ctrl(c.to_ascii_lowercase());
        }
    }
    let mut parts = Vec::new();
    if ctrl {
        parts.push("Control");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    parts.push(base);
    Key::Chord(parts.join("+"))
}

impl vte::Perform for State {
    fn print(&mut self, c: char) {
        if self.ss3 {
            self.ss3 = false;
            if self.pasting {
                return;
            }
            let named = match c {
                'A' => Some("ArrowUp"),
                'B' => Some("ArrowDown"),
                'C' => Some("ArrowRight"),
                'D' => Some("ArrowLeft"),
                'H' => Some("Home"),
                'F' => Some("End"),
                'P' => Some("F1"),
                'Q' => Some("F2"),
                'R' => Some("F3"),
                'S' => Some("F4"),
                _ => None,
            };
            if let Some(name) = named {
                self.out.push(TermInput::Key(Key::Named(name)));
            }
            return;
        }
        if self.pasting {
            self.push_paste(c);
        } else {
            self.out.push(TermInput::Key(Key::Char(c)));
        }
    }

    fn execute(&mut self, byte: u8) {
        self.ss3 = false;
        if self.pasting {
            match byte {
                b'\r' | b'\n' => self.push_paste('\n'),
                b'\t' => self.push_paste('\t'),
                _ => {}
            }
            return;
        }
        let key = match byte {
            b'\r' => Key::Named("Enter"),
            b'\n' => Key::Ctrl('j'),
            b'\t' => Key::Named("Tab"),
            0x7f | 0x08 => Key::Named("Backspace"),
            0x1b => Key::Named("Escape"),
            0x1c => Key::Ctrl('\\'),
            1..=26 => Key::Ctrl((b'a' + byte - 1) as char),
            _ => return,
        };
        self.out.push(TermInput::Key(key));
    }

    fn csi_dispatch(
        &mut self,
        params: &vte::Params,
        intermediates: &[u8],
        ignore: bool,
        action: char,
    ) {
        if ignore {
            return;
        }
        self.ss3 = false;
        let p: Vec<u16> = params
            .iter()
            .map(|sub| sub.first().copied().unwrap_or(0))
            .collect();
        // Bracketed paste: 200~ start, 201~ end
        if intermediates.is_empty() && action == '~' && p.first() == Some(&200) {
            self.pasting = true;
            self.paste_buf.clear();
            return;
        }
        if intermediates.is_empty() && action == '~' && p.first() == Some(&201) {
            self.pasting = false;
            let text = std::mem::take(&mut self.paste_buf);
            self.out.push(TermInput::Paste(text));
            return;
        }
        if self.pasting {
            return;
        }
        // SGR mouse: ESC [ < btn ; col ; row M/m
        if intermediates == [b'<'] && matches!(action, 'M' | 'm') && p.len() >= 3 {
            let btn = p[0];
            let col = i32::from(p[1].saturating_sub(1));
            let row = i32::from(p[2].saturating_sub(1));
            let kind = if btn == 64 {
                MouseKind::WheelUp
            } else if btn == 65 {
                MouseKind::WheelDown
            } else if btn & 32 != 0 {
                MouseKind::Move
            } else if action == 'm' {
                MouseKind::Up
            } else {
                MouseKind::Down
            };
            self.out
                .push(TermInput::Mouse(MouseEvent { col, row, kind }));
            return;
        }
        // Cursor position report: ESC [ row ; col R (or Shift/Ctrl/Alt+F3 when no query is pending).
        if intermediates.is_empty() && action == 'R' && p.len() >= 2 {
            if !self.expect_cursor_pos && p[0] == 1 && (2..=16).contains(&p[1]) {
                self.out.push(TermInput::Key(format_modified("F3", p[1])));
            } else {
                self.out.push(TermInput::CursorPos {
                    row: usize::from(p[0]),
                    col: usize::from(p[1]),
                });
            }
            return;
        }
        // xterm modifyOtherKeys: ESC [ 27 ; mods ; code ~
        if action == '~' && p.len() >= 3 && p[0] == 27 {
            let mods = p[1];
            let code = p[2];
            let base = match code {
                13 => Some("Enter".to_string()),
                9 => Some("Tab".to_string()),
                27 => Some("Escape".to_string()),
                127 => Some("Backspace".to_string()),
                32 => Some("Space".to_string()),
                c => char::from_u32(u32::from(c)).map(|ch| ch.to_string()),
            };
            if let Some(base) = base {
                self.out.push(TermInput::Key(format_modified(&base, mods)));
            }
            return;
        }
        // Kitty keyboard protocol: ESC [ codepoint ; mods u
        if action == 'u' {
            let code = p.first().copied().unwrap_or(0);
            let mods = p.get(1).copied().unwrap_or(1);
            let base = match code {
                13 => Some("Enter".to_string()),
                9 => Some("Tab".to_string()),
                27 => Some("Escape".to_string()),
                127 => Some("Backspace".to_string()),
                32 => Some("Space".to_string()),
                c => char::from_u32(u32::from(c)).map(|ch| ch.to_string()),
            };
            if let Some(base) = base {
                self.out.push(TermInput::Key(format_modified(&base, mods)));
            }
            return;
        }
        let mods = p.get(1).copied().unwrap_or(1);
        let named = match action {
            'A' => Some("ArrowUp"),
            'B' => Some("ArrowDown"),
            'C' => Some("ArrowRight"),
            'D' => Some("ArrowLeft"),
            'H' => Some("Home"),
            'F' => Some("End"),
            'Z' => {
                self.out.push(TermInput::Key(Key::BackTab));
                return;
            }
            '~' => match p.first().copied().unwrap_or(0) {
                1 | 7 => Some("Home"),
                3 => Some("Delete"),
                4 | 8 => Some("End"),
                5 => Some("PageUp"),
                6 => Some("PageDown"),
                _ => None,
            },
            _ => None,
        };
        if let Some(name) = named {
            self.out.push(TermInput::Key(format_modified(name, mods)));
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], _ignore: bool, byte: u8) {
        if intermediates.is_empty() && byte == b'O' {
            self.ss3 = true;
            return;
        }
        self.ss3 = false;
        if self.pasting {
            return;
        }
        if byte.is_ascii_graphic() {
            let ch = byte as char;
            self.out
                .push(TermInput::Key(Key::Chord(format!("Alt+{ch}"))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_handles_trailing_escape_split_csi_and_ss3() {
        let mut dec = Decoder::new();
        let mut evs = dec.feed(b"iAB\x7f!\r\x1b");
        assert!(dec.has_pending_escape(), "trailing 0x1b waits for timeout");
        evs.extend(dec.flush_escape());
        assert!(!dec.has_pending_escape());
        assert_eq!(
            evs,
            vec![
                TermInput::Key(Key::Char('i')),
                TermInput::Key(Key::Char('A')),
                TermInput::Key(Key::Char('B')),
                TermInput::Key(Key::Named("Backspace")),
                TermInput::Key(Key::Char('!')),
                TermInput::Key(Key::Named("Enter")),
                TermInput::Key(Key::Named("Escape")),
            ]
        );

        // Split CSI across reads: `0x1b` then `[A` -> ArrowUp (no spurious Escape).
        assert!(dec.feed(b"\x1b").is_empty());
        assert!(dec.has_pending_escape());
        assert_eq!(dec.feed(b"[A"), vec![TermInput::Key(Key::Named("ArrowUp"))]);
        assert!(!dec.has_pending_escape());

        // Double Escape + timeout -> 2 Escapes.
        let mut dbl = dec.feed(b"\x1b\x1b");
        dbl.extend(dec.flush_escape());
        assert_eq!(
            dbl,
            vec![
                TermInput::Key(Key::Named("Escape")),
                TermInput::Key(Key::Named("Escape")),
            ]
        );

        // SS3 application-mode arrow keys and F1..F4 (no literal P/Q/R/S leaked).
        assert_eq!(
            dec.feed(b"\x1bOA\x1bOB\x1bOP\x1bOQ\x1bOR\x1bOS\x1bOZ"),
            vec![
                TermInput::Key(Key::Named("ArrowUp")),
                TermInput::Key(Key::Named("ArrowDown")),
                TermInput::Key(Key::Named("F1")),
                TermInput::Key(Key::Named("F2")),
                TermInput::Key(Key::Named("F3")),
                TermInput::Key(Key::Named("F4")),
            ]
        );

        // CSI 1;2R is Shift+F3 when no cursor-position query is pending, and CursorPos when expected.
        assert_eq!(
            dec.feed(b"\x1b[1;2R"),
            vec![TermInput::Key(Key::Chord("Shift+F3".into()))]
        );
        dec.set_expect_cursor_pos(true);
        assert_eq!(
            dec.feed(b"\x1b[1;2R"),
            vec![TermInput::CursorPos { row: 1, col: 2 }]
        );
        dec.set_expect_cursor_pos(false);

        // Single-chunk bracketed paste containing ESC ESC and ESC CR must not emit Escape or Alt+Enter.
        let pasted = dec.feed(b"\x1b[200~hi\x1b\x1b\x1b\rbye\x1b[201~");
        assert_eq!(pasted, vec![TermInput::Paste("hi\nbye".into())]);

        // Unterminated huge paste is capped at MAX_PASTE_BYTES.
        let mut dec2 = Decoder::new();
        let mut huge = Vec::from(&b"\x1b[200~"[..]);
        huge.resize(huge.len() + MAX_PASTE_BYTES + 1024, b'x');
        huge.extend_from_slice(b"\x1b[201~");
        let capped = dec2.feed(&huge);
        match capped.as_slice() {
            [TermInput::Paste(s)] => assert_eq!(s.len(), MAX_PASTE_BYTES),
            other => panic!("expected single capped paste, got {other:?}"),
        }
    }
}
