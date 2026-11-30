//! The judge: for each refusal a program meets through the fallback, whether
//! it is a row of the store's refusal table, names both columns, and gives
//! advice that, applied to the program by the rule stated here for its code,
//! runs without a refusal and writes exactly what the refused program asked
//! to write: the state it leaves when run with every hold check suppressed.

use super::table::{Kind, Shape};
use super::world::{reads_pose, run, Access, Col, Program, State, Step, World, COLS};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// One row of the refusal table: its code and its sentence's pieces.
pub struct Row {
    pub code: String,
    pieces: Vec<Piece>,
}

enum Piece {
    Text(String),
    Arg(String),
}

/// The rows of the store's refusal table, read from its source.
pub fn rows() -> Vec<Row> {
    let source = include_str!("../../src/refusal.rs");
    let mut rows = Vec::new();
    for line in source.lines() {
        let Some(at) = line.find(") = \"E") else {
            continue;
        };
        let rest = &line[at + 5..];
        let code = rest[..rest.find('"').unwrap()].to_string();
        let sentence = &rest[code.len() + 4..rest.rfind("\";").unwrap()];
        let mut pieces = Vec::new();
        let mut text = sentence;
        while let Some(open) = text.find('{') {
            let close = open + text[open..].find('}').unwrap();
            pieces.push(Piece::Text(text[..open].to_string()));
            pieces.push(Piece::Arg(text[open + 1..close].to_string()));
            text = &text[close + 1..];
        }
        pieces.push(Piece::Text(text.to_string()));
        rows.push(Row { code, pieces });
    }
    rows
}

/// A refusal read as a row: its code and the columns it names.
pub struct Coded {
    pub code: String,
    pub read: String,
    pub held: String,
    pub text: String,
}

/// The row `text` begins with, and its arguments, or `None` when it is no row.
pub fn coded(rows: &[Row], text: &str) -> Option<Coded> {
    'rows: for row in rows {
        let mut args: HashMap<&str, &str> = HashMap::new();
        let mut at = 0;
        for (i, piece) in row.pieces.iter().enumerate() {
            match piece {
                Piece::Text(t) => {
                    if !text[at..].starts_with(t.as_str()) {
                        continue 'rows;
                    }
                    at += t.len();
                }
                Piece::Arg(name) => {
                    let next = match row.pieces.get(i + 1) {
                        Some(Piece::Text(t)) if !t.is_empty() => t.as_str(),
                        _ => " (",
                    };
                    let Some(len) = text[at..].find(next) else {
                        continue 'rows;
                    };
                    let value = &text[at..at + len];
                    let numeric = matches!(name.as_str(), "index" | "generation");
                    if numeric && !value.bytes().all(|b| b.is_ascii_digit()) {
                        continue 'rows;
                    }
                    if *args.entry(name).or_insert(value) != value {
                        continue 'rows;
                    }
                    at += len;
                }
            }
        }
        let arg = |n: &str| args.get(n).map_or(String::new(), |v| v.to_string());
        return Some(Coded {
            code: row.code.clone(),
            read: arg("read"),
            held: arg("held"),
            text: text.to_string(),
        });
    }
    None
}

/// The column a refusal that is no row names first.
fn named(text: &str) -> &str {
    text.split('`').nth(1).unwrap_or("")
}

/// What a program came to.
#[derive(Debug)]
pub enum Verdict {
    /// It ran and wrote what it asked to.
    Ran,
    /// Refused, not through the fallback, and not a row: not judged.
    Plain,
    /// Refused through the fallback, and the refusal holds.
    Holds(String),
    /// Refused through the fallback, and the refusal fails: the cause.
    Fails(String),
    /// A refusal that is a row, of no hold taken through the fallback.
    Stray(String),
}

/// Runs a program and catches its refusal.
pub fn attempt(
    world: &World,
    shapes: &[Shape],
    p: &Program,
    suppressed: bool,
) -> Result<State, String> {
    catch_unwind(AssertUnwindSafe(|| run(world, shapes, p, suppressed))).map_err(|panic| {
        let text = panic.downcast_ref::<String>().cloned();
        text.or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default()
    })
}

/// The shapes by their terms, for the advice that changes a query's terms.
pub type ByTerms = HashMap<Vec<(Kind, Col)>, usize>;

pub fn by_terms(shapes: &[Shape]) -> ByTerms {
    shapes
        .iter()
        .enumerate()
        .map(|(i, s)| (s.terms.clone(), i))
        .collect()
}

/// What a refusal's advice offers, each an alternative a program may take:
/// every program of an offer must run and write what was meant, but of an
/// offer `any`, one is enough (a filter of the reader's choosing).
struct Offer {
    name: String,
    programs: Vec<Program>,
    any: bool,
}

/// The rule for each code, applied to the refused program. `program` is one
/// step: an access alone, refused by its own holds, or one run inside another.
fn advice(c: &Coded, p: &Program, shapes: &[Shape], by: &ByTerms) -> Vec<Offer> {
    let step = &p[0];
    let one = |name: &str, q: Program| Offer {
        name: name.into(),
        programs: vec![q],
        any: false,
    };
    // End the first before the second begins: the inner access runs after the
    // outer ends, once for each row the outer visited, at the same entity.
    let deferred = || {
        let mut q = p.clone();
        q[0].deferred = true;
        one("end the first", q)
    };
    let mut offers = Vec::new();
    match c.code.as_str() {
        // One query reads `WorldPose` and writes `Transform`: a query of the
        // same rows that only reads first, then the query without its reads of
        // `WorldPose` (its terms and `with` filters of it), which visits the
        // same rows, since every row of `Transform` is a row of `WorldPose`.
        "E0485" => {
            let Access::Query {
                shape,
                filters,
                way,
            } = &step.access
            else {
                return vec![one("read first, then write", p.clone())];
            };
            let terms = &shapes[*shape].terms;
            let read: Vec<_> = terms
                .iter()
                .map(|&(k, c)| (if k == Kind::Mut { Kind::Ref } else { k }, c))
                .collect();
            let written: Vec<_> = terms
                .iter()
                .copied()
                .filter(|&(k, c)| !(c == Col::WorldPose && k != Kind::Mut))
                .collect();
            let kept: Vec<_> = filters
                .iter()
                .copied()
                .filter(|&f| f != (Col::WorldPose, false))
                .collect();
            let first = Step {
                access: Access::Query {
                    shape: by[&read],
                    filters: filters.clone(),
                    way: *way,
                },
                delta: 0,
                inner: None,
                deferred: false,
            };
            let second = Step {
                access: Access::Query {
                    shape: by[&written],
                    filters: kept,
                    way: *way,
                },
                ..step.clone()
            };
            offers.push(one("read first, then write", vec![first, second]));
        }
        // The refused query writes nothing: removed, with what runs inside it.
        "E0525" => {
            let mut q = p.clone();
            match q[0].inner.is_some() {
                true => q[0].inner = None,
                false => q.clear(),
            }
            offers.push(one("remove the query", q));
        }
        _ => offers.push(deferred()),
    }
    // A row that offers a filter: `.without::<X>()` on the refused query, for
    // some column X.
    if c.text.contains(".without::<…>()") {
        if let Some((Access::Query { .. }, _)) = &step.inner {
            let programs = COLS
                .iter()
                .map(|&x| {
                    let mut q = p.clone();
                    if let Some((Access::Query { filters, .. }, _)) = &mut q[0].inner {
                        filters.push((x, true));
                    }
                    q
                })
                .collect();
            offers.push(Offer {
                name: "add a filter".into(),
                programs,
                any: true,
            });
        }
    }
    offers
}

/// Judges one program against what it asked to write.
pub fn judge(world: &World, shapes: &[Shape], by: &ByTerms, rows: &[Row], p: &Program) -> Verdict {
    let meant = match attempt(world, shapes, p, true) {
        Ok(state) => state,
        Err(text) => return Verdict::Fails(format!("panics with every check off: {text}")),
    };
    let text = match attempt(world, shapes, p, false) {
        Ok(state) if state == meant => return Verdict::Ran,
        Ok(_) => return Verdict::Fails("runs and writes other rows than it asked to".into()),
        Err(text) => text,
    };
    let found = coded(rows, &text);
    let column = found.as_ref().map_or(named(&text), |c| c.held.as_str());
    // Through the fallback: `Transform` is refused, and an access of the
    // program reads `WorldPose`, so holds `Transform` for it.
    let step = &p[0];
    let reads = reads_pose(shapes, &step.access)
        || step
            .inner
            .as_ref()
            .is_some_and(|(a, _)| reads_pose(shapes, a));
    let through = column == "Transform" && reads;
    let Some(c) = found else {
        return match through {
            true => Verdict::Fails(format!("uncoded: names `{column}` alone")),
            false => Verdict::Plain,
        };
    };
    if !through {
        return Verdict::Stray(c.code);
    }
    if !(c.read == "WorldPose" && c.held == "Transform") {
        return Verdict::Fails(format!("{} names `{}` and `{}`", c.code, c.read, c.held));
    }
    for offer in advice(&c, p, shapes, by) {
        let tried: Vec<_> = offer
            .programs
            .iter()
            .map(|q| tried(world, shapes, rows, q, &meant))
            .collect();
        let holds = match offer.any {
            true => tried.iter().any(Result::is_ok),
            false => tried.iter().all(Result::is_ok),
        };
        if !holds {
            let why = tried.into_iter().find_map(Result::err).unwrap_or_default();
            return Verdict::Fails(format!("{}: \"{}\" {why}", c.code, offer.name));
        }
    }
    Verdict::Holds(c.code)
}

/// Whether an advised program runs and writes what was meant, or how it fails.
pub fn tried(
    world: &World,
    shapes: &[Shape],
    rows: &[Row],
    q: &Program,
    meant: &State,
) -> Result<(), String> {
    match attempt(world, shapes, q, false) {
        Ok(state) if state == *meant => Ok(()),
        Ok(_) => Err("writes other rows than were meant".to_string()),
        Err(t) => Err(match coded(rows, &t) {
            Some(again) => format!("is refused again, {}", again.code),
            None if t.contains("at most four") => "panics: a fifth filter".into(),
            None => format!("is refused, uncoded, naming `{}`", named(&t)),
        }),
    }
}
