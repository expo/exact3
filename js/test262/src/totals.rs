//! Totals by directory and by first failure reason, and the ledger an
//! engine's run is compared with.
use crate::run::State;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write;

/// Counts of each state, in [`State::NAMES`] order.
pub type Counts = [usize; 7];

#[derive(Default)]
pub struct Totals {
    /// By top-level area and second-level directory below `test/`.
    pub dirs: BTreeMap<String, Counts>,
    /// By directory, the paths of its `passed` and its `passed-strict` files.
    pub passing: BTreeMap<String, [Vec<String>; 2]>,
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

/// The first 16 hex digits of SHA-256 over `names`, sorted, one per line:
/// which files pass in a directory, so a swap of one for another shows.
pub fn names_digest(names: &[String]) -> String {
    let mut sorted: Vec<&String> = names.iter().collect();
    sorted.sort();
    let mut h = Sha256::new();
    for n in sorted {
        h.update(n.as_bytes());
        h.update(b"\n");
    }
    h.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The first reason of a state, with numbers and quoted text folded so that
/// tests failing for the same cause share one line.
pub fn reason(state: &State) -> Option<String> {
    let (mut out, text) = match state {
        State::Passed | State::PassedStrict => return None,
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
        let dir = directory(path);
        let names = self.passing.entry(dir.clone()).or_default();
        match state {
            State::Passed => names[0].push(path.to_string()),
            State::PassedStrict => names[1].push(path.to_string()),
            _ => {}
        }
        self.dirs.entry(dir).or_default()[state.index()] += 1;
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

    /// One ledger line's fields after the directory: the counts, then the
    /// digests of the `passed` and the `passed-strict` names.
    fn fields(&self, dir: &str, c: &Counts) -> Vec<String> {
        let mut out: Vec<String> = c.iter().map(|n| n.to_string()).collect();
        let none = [Vec::new(), Vec::new()];
        let names = self.passing.get(dir).unwrap_or(&none);
        out.extend(names.iter().map(|n| names_digest(n)));
        out
    }

    /// The ledger's text: one line per directory.
    pub fn ledger(&self, engine: &str) -> String {
        let mut out = format!(
            "# Test262 states per directory for {engine}: {}, then the digests of the \
             passed and the passed-strict file names (js/test262/README.md)\n",
            State::NAMES.join(" ")
        );
        for (dir, c) in &self.dirs {
            writeln!(out, "{dir} {}", self.fields(dir, c).join(" ")).unwrap();
        }
        out
    }

    /// Every difference from a ledger's text, one line each: any change in a
    /// count or in which files pass, in either direction.
    pub fn compare(&self, ledger: &str) -> Vec<String> {
        let mut want: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for line in ledger
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        {
            let mut parts = line.split_whitespace();
            let dir = parts.next().unwrap_or("").to_string();
            want.insert(dir, parts.map(str::to_string).collect());
        }
        let mut out = Vec::new();
        for (dir, c) in &self.dirs {
            let run = self.fields(dir, c);
            match want.remove(dir) {
                None => out.push(format!("{dir}: not in the ledger; record it")),
                Some(w) if w == run => {}
                Some(w) => {
                    let was = |i: usize| w.get(i).and_then(|n| n.parse().ok()).unwrap_or(0);
                    let what = if c[0] < was(0) || c[1] < was(1) {
                        "passed fell"
                    } else if w[..7.min(w.len())] == run[..7] {
                        "same counts, other files pass"
                    } else {
                        "changed"
                    };
                    out.push(format!(
                        "{dir}: {what}: ledger {}, run {}",
                        w.join(" "),
                        run.join(" ")
                    ));
                }
            }
        }
        for dir in want.keys() {
            out.push(format!("{dir}: in the ledger, absent from the run"));
        }
        out
    }

    /// A Markdown table of `rows`, with the share the design's bars read:
    /// files `passed` or `passed-strict` over the files not `unsupported`.
    pub fn table(rows: &BTreeMap<String, Counts>) -> String {
        let mut out = format!(
            "| Directory | Tests | {} | Pass % |\n|---|---:|",
            State::NAMES.join(" | ")
        );
        out.push_str(&"---:|".repeat(8));
        out.push('\n');
        let mut all = [0; 7];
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
        let selected = n - c[6];
        let pct = if selected == 0 {
            0.0
        } else {
            100.0 * (c[0] + c[1]) as f64 / selected as f64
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
