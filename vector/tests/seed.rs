//! Seeded mutations of the lowering's path reading, for the checks only:
//! each rewrites `d` so the kernel's parser reads it as a wrong parser would.

/// A mutation of the lowering, used only by the checks to show they refuse it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seed {
    /// Every arc's sweep flag inverted.
    SweepInverted,
    /// Every relative command read as absolute.
    RelativeAsAbsolute,
    /// Every closepath dropped.
    MissingClose,
}

/// `d` rewritten under `seed`.
pub fn rewrite(d: &str, seed: Seed) -> String {
    let mut out = String::new();
    let mut command = b'M';
    let mut arg = 0usize;
    let mut tokens = Tokens { s: d.as_bytes(), i: 0 };
    loop {
        let flag = matches!(command, b'a' | b'A') && matches!(arg % 7, 3 | 4);
        let Some(t) = tokens.next(flag) else { break };
        match t {
            Token::Command(c) => {
                command = c;
                arg = 0;
                match (seed, c) {
                    (Seed::MissingClose, b'z' | b'Z') => {}
                    (Seed::RelativeAsAbsolute, c) if c.is_ascii_lowercase() && c != b'z' => {
                        out.push(c.to_ascii_uppercase() as char)
                    }
                    _ => out.push(c as char),
                }
                out.push(' ');
            }
            Token::Number(n) => {
                // The sweep flag is the fifth of each arc's seven numbers.
                let flip = seed == Seed::SweepInverted && matches!(command, b'a' | b'A') && arg % 7 == 4;
                if flip {
                    out.push_str(if n == "0" { "1" } else { "0" });
                } else {
                    out.push_str(n);
                }
                out.push(' ');
                arg += 1;
            }
        }
    }
    out
}

enum Token<'a> {
    Command(u8),
    Number(&'a str),
}

struct Tokens<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Tokens<'a> {
    fn next(&mut self, flag: bool) -> Option<Token<'a>> {
        while self.i < self.s.len() && (self.s[self.i].is_ascii_whitespace() || self.s[self.i] == b',') {
            self.i += 1;
        }
        let c = *self.s.get(self.i)?;
        if c.is_ascii_alphabetic() && c != b'e' && c != b'E' {
            self.i += 1;
            return Some(Token::Command(c));
        }
        let start = self.i;
        // An arc flag is one digit, possibly with no separator after it.
        if flag {
            self.i += 1;
            return Some(Token::Number(std::str::from_utf8(&self.s[start..self.i]).ok()?));
        }
        let mut j = self.i;
        if matches!(self.s[j], b'+' | b'-') {
            j += 1;
        }
        let mut dot = false;
        while j < self.s.len() {
            let b = self.s[j];
            if b.is_ascii_digit() {
                j += 1;
            } else if b == b'.' && !dot {
                dot = true;
                j += 1;
            } else if (b == b'e' || b == b'E') && j > start {
                j += 1;
                if j < self.s.len() && matches!(self.s[j], b'+' | b'-') {
                    j += 1;
                }
            } else {
                break;
            }
        }
        self.i = j.max(start + 1);
        Some(Token::Number(std::str::from_utf8(&self.s[start..self.i]).ok()?))
    }
}
