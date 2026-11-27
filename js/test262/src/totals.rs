//! Totals by directory and by first failure reason, and the ledger an
//! engine's run is compared with.
use crate::run::State;
use std::collections::BTreeMap;
use std::fmt::Write;

/// Counts of each state, in [`State::NAMES`] order.
pub type Counts = [usize; 6];

#[derive(Default)]
pub struct Totals {
    /// By top-level area and second-level directory below `test/`.
    pub dirs: BTreeMap<String, Counts>,
    /// Non-passing tests by their normalised first reason.
    pub reasons: BTreeMap<String, usize>,
    pub selected: usize,
}

/// `test/built-ins/Array/from/x.js` is in `built-ins/Array`.
pub fn directory(path: &str) -> String {
    let rest = path.strip_prefix("test/").unwrap_or(path);
    let mut parts = rest.split('/');
    let area = parts.next().unwrap_or("");
    match parts.next() {
        Some(dir) if !dir.ends_with(".js") => format!("{area}/{dir}"),
        _ => area.to_string(),
    }
}

/// The first reason of a state, with numbers and quoted text folded so that
/// tests failing for the same cause share one line.
pub fn reason(state: &State) -> Option<String> {
    let (mut out, text) = match state {
        State::Passed => return None,
        State::Failed(d) => ("failed: ".to_string(), d.as_str()),
        State::Refused(code, d) => (format!("refused {code}: "), d.as_str()),
        State::Trapped(d) => ("trapped: ".into(), d.as_str()),
        State::TimedOut => ("timed out".into(), ""),
        State::Unsupported(f) => (format!("unsupported: {f}"), ""),
    };
    let mut quote = None;
    for c in text.chars() {
        match quote {
            Some(q) if c == q => {
                out.push('…');
                out.push(c);
                quote = None;
            }
            Some(_) => {}
            None if c == '\'' || c == '"' || c == '`' => {
                out.push(c);
                quote = Some(c);
            }
            None if c.is_ascii_digit() => {
                if !out.ends_with('N') {
                    out.push('N')
                }
            }
            None if c.is_whitespace() || c.is_control() => {
                if !out.ends_with(' ') {
                    out.push(' ')
                }
            }
            None => out.push(c),
        }
        if out.chars().count() >= 140 {
            break;
        }
    }
    Some(out.trim().to_string())
}

impl Totals {
    pub fn add(&mut self, path: &str, state: &State) {
        self.selected += 1;
        self.dirs.entry(directory(path)).or_default()[state.index()] += 1;
        if let Some(r) = reason(state) {
            *self.reasons.entry(r).or_default() += 1;
        }
    }

    /// The sum of every state over every directory.
    pub fn counted(&self) -> usize {
        self.dirs.values().flatten().sum()
    }

    pub fn areas(&self) -> BTreeMap<String, Counts> {
        let mut out: BTreeMap<String, Counts> = BTreeMap::new();
        for (dir, c) in &self.dirs {
            let row = out
                .entry(dir.split('/').next().unwrap_or("").to_string())
                .or_default();
            for (a, b) in row.iter_mut().zip(c) {
                *a += b;
            }
        }
        out
    }

    /// The ledger's text: one line per directory.
    pub fn ledger(&self, engine: &str) -> String {
        let mut out = format!(
            "# Test262 states per directory for {engine}: {}\n",
            State::NAMES.join(" ")
        );
        for (dir, c) in &self.dirs {
            let counts: Vec<String> = c.iter().map(|n| n.to_string()).collect();
            writeln!(out, "{dir} {}", counts.join(" ")).unwrap();
        }
        out
    }

    /// Every difference from a ledger's text, one line each. Fewer passing
    /// tests is a regression; any other difference waits for the ledger.
    pub fn compare(&self, ledger: &str) -> Vec<String> {
        let mut want: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for line in ledger
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        {
            let mut parts = line.split_whitespace();
            let dir = parts.next().unwrap_or("").to_string();
            want.insert(
                dir,
                parts.map(|n| n.parse().unwrap_or(usize::MAX)).collect(),
            );
        }
        let mut out = Vec::new();
        for (dir, c) in &self.dirs {
            match want.remove(dir) {
                None => out.push(format!("{dir}: not in the ledger; record it")),
                Some(w) if w[..] == c[..] => {}
                Some(w) => {
                    let what = if c[0] < w.first().copied().unwrap_or(0) {
                        "passed fell"
                    } else {
                        "changed"
                    };
                    out.push(format!("{dir}: {what}: ledger {w:?}, run {c:?}"));
                }
            }
        }
        for dir in want.keys() {
            out.push(format!("{dir}: in the ledger, absent from the run"));
        }
        out
    }

    /// A Markdown table of `rows`, with the passing share.
    pub fn table(rows: &BTreeMap<String, Counts>) -> String {
        let mut out = format!(
            "| Directory | Tests | {} | Pass % |\n|---|---:|",
            State::NAMES.join(" | ")
        );
        out.push_str(&"---:|".repeat(7));
        out.push('\n');
        let mut all = [0; 6];
        for (dir, c) in rows {
            Self::row(&mut out, dir, c);
            for (a, b) in all.iter_mut().zip(c) {
                *a += b;
            }
        }
        Self::row(&mut out, "all", &all);
        out
    }

    fn row(out: &mut String, name: &str, c: &Counts) {
        let n: usize = c.iter().sum();
        let pct = if n == 0 {
            0.0
        } else {
            100.0 * c[0] as f64 / n as f64
        };
        let counts: Vec<String> = c.iter().map(|n| n.to_string()).collect();
        writeln!(out, "| {name} | {n} | {} | {pct:.1} |", counts.join(" | ")).unwrap();
    }

    /// Reasons, most frequent first.
    pub fn ranked(&self) -> Vec<(&str, usize)> {
        let mut v: Vec<_> = self.reasons.iter().map(|(r, n)| (r.as_str(), *n)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        v
    }
}
