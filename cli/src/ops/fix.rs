//! `exact fix`: applies the machine-applicable edits of a file of records.
//!
//! The run is refused whole only when there is nothing to enumerate: the
//! records file cannot be read as records. Otherwise every edit of every
//! record, consequences included, becomes an item ([`model`]); each file is
//! decided on its own, its items together ([`file`]); and the result is
//! derived from the items and the records.

mod file;
mod model;
mod replace;

use std::io::Read;
use std::path::{Path, PathBuf};

use exact_diag::{ids, Action, Applicability, Diagnostic, Fix, Range};
use exact_op::{every, Outcome as Envelope, Request};
use serde_json::Value;

use model::{Asked, File, Item, Outcome, Reason};

const NOTHING_CHANGED: &str = "No file was changed.";

/// The records of an envelope or of an array, and the command that produced
/// them when an envelope's receipt says.
struct Records {
    records: Vec<Diagnostic>,
    producer: Option<Vec<String>>,
}

fn malformed(path: &str, message: String, range: Option<Range>) -> Diagnostic {
    let mut d = Diagnostic::new(ids::FIX_RECORDS_MALFORMED, message)
        .lost(NOTHING_CHANGED)
        .expected(
            "a result envelope from `exact <verb> --json`, or a JSON array of diagnostic records",
        )
        .fix(Fix::command(
            "See what `fix` reads",
            Applicability::None,
            ["exact", "help", "fix"],
        ));
    if let Some(range) = range {
        d = d.range(range);
    } else {
        d = d.actual(format!("`{path}`"));
    }
    d
}

fn parse_records(path: &str, bytes: &[u8]) -> Result<Records, Box<Diagnostic>> {
    let text = String::from_utf8_lossy(bytes);
    let value: Value = serde_json::from_slice(bytes).map_err(|e| {
        let offset = text
            .split_inclusive('\n')
            .take(e.line().saturating_sub(1))
            .map(str::len)
            .sum::<usize>()
            + e.column().saturating_sub(1);
        let offset = offset.min(text.len());
        let range = Range::in_text(path, &text, offset, offset);
        // The range carries the position; serde's message ends with its own.
        let message = e.to_string();
        let message = message
            .rsplit_once(" at line ")
            .map_or(message.as_str(), |(m, _)| m);
        Box::new(malformed(
            path,
            format!("`{path}` is not JSON: {message}"),
            Some(range),
        ))
    })?;
    let (items, producer) = match value {
        Value::Array(items) => (items, None),
        Value::Object(mut envelope) => match envelope.remove("findings") {
            Some(Value::Array(items)) => {
                let argv = envelope.get("receipt").and_then(|r| r.get("argv")).cloned();
                (items, argv.and_then(|a| serde_json::from_value(a).ok()))
            }
            _ => {
                return Err(Box::new(malformed(
                    path,
                    format!("`{path}` is an object without `findings`"),
                    None,
                )))
            }
        },
        _ => {
            return Err(Box::new(malformed(
                path,
                format!("`{path}` is neither an envelope nor an array"),
                None,
            )))
        }
    };
    let mut records = Vec::new();
    for (i, item) in items.into_iter().enumerate() {
        match serde_json::from_value(item) {
            Ok(d) => records.push(d),
            Err(e) => {
                return Err(Box::new(malformed(
                    path,
                    format!("record {i} of `{path}` is not a record: {e}"),
                    None,
                )))
            }
        }
    }
    Ok(Records { records, producer })
}

fn read_bytes(reader: impl Read) -> Result<Vec<u8>, String> {
    const LIMIT: usize = 16 * 1024 * 1024;
    let mut buf = Vec::new();
    reader
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| file::io_detail(&e))?;
    if buf.len() > LIMIT {
        return Err(format!("input exceeds {LIMIT} byte limit"));
    }
    Ok(buf)
}

/// Reads the records file (or stdin when `path == "-"`), or refuses the run with the reason.
fn read_records(request: &Request, path: &str) -> Result<Records, Box<Diagnostic>> {
    let bytes = if path == "-" {
        read_bytes(std::io::stdin())
    } else {
        std::fs::File::open(request.cwd.join(path))
            .map_err(|e| file::io_detail(&e))
            .and_then(read_bytes)
    }
    .map_err(|detail| {
        let (line, at) = super::target_at(request);
        let message = match path {
            "-" => "cannot read stdin".into(),
            _ => format!("cannot read `{path}`"),
        };
        Box::new(malformed(path, message, Some(line.token(at))).actual(detail))
    })?;
    parse_records(path, &bytes)
}

/// What a path names: the file it resolves to, or, when it resolves to
/// nothing, the path without `.` parts.
fn identity(cwd: &Path, written: &str) -> PathBuf {
    let joined = cwd.join(written);
    std::fs::canonicalize(&joined).unwrap_or_else(|_| joined.components().collect())
}

/// Every edit of every record, in order: records depth first, then each
/// record's fixes and each fix's files.
fn enumerate<'a>(records: &[&'a Diagnostic], cwd: &Path) -> Vec<Asked<'a>> {
    let mut asked = Vec::new();
    for (record, d) in records.iter().enumerate() {
        for fix in &d.fixes {
            let Action::Edit { files } = &fix.action else {
                continue;
            };
            asked.extend(files.iter().map(|edit| Asked {
                record,
                fix,
                edit,
                file: File {
                    written: edit.file.clone(),
                    identity: identity(cwd, &edit.file),
                },
            }));
        }
    }
    asked
}

/// Decides each file on its own, in order of first appearance, and gives
/// every item its outcome: its file's, or skipped when it needs a reader.
fn decide<'a>(asked: Vec<Asked<'a>>, dry_run: bool) -> Vec<Item<'a>> {
    let machine = |a: &Asked| a.fix.applicability == Applicability::MachineApplicable;
    let mut files: Vec<(&Path, Outcome)> = Vec::new();
    for a in asked.iter().filter(|a| machine(a)) {
        if files.iter().any(|(p, _)| *p == a.file.identity) {
            continue;
        }
        let edits: Vec<_> = asked
            .iter()
            .filter(|b| machine(b) && b.file.identity == a.file.identity)
            .map(|b| b.edit)
            .collect();
        files.push((
            &a.file.identity,
            file::decide(&a.file.identity, &edits, dry_run),
        ));
    }
    let outcome = |a: &Asked| match files.iter().find(|(p, _)| *p == a.file.identity) {
        Some((_, outcome)) if machine(a) => outcome.clone(),
        _ => Outcome::Skipped(Reason {
            id: ids::FIX_NOT_MACHINE_APPLICABLE,
            detail: a.fix.applicability.describe().to_string(),
        }),
    };
    let outcomes: Vec<Outcome> = asked.iter().map(outcome).collect();
    asked
        .into_iter()
        .zip(outcomes)
        .map(|(a, o)| Item::new(a, o))
        .collect()
}

pub fn run(request: &Request) -> Envelope {
    let path = request
        .target
        .as_deref()
        .expect("the row requires a target");
    let dry_run = request.flag("dry-run");
    let Records { records, producer } = match read_records(request, path) {
        Ok(records) => records,
        Err(d) => return Envelope::refused(vec![*d]),
    };
    let records: Vec<&Diagnostic> = records.iter().flat_map(every).collect();
    let items = decide(enumerate(&records, &request.cwd), dry_run);
    Envelope {
        result: model::result(&items, &records, dry_run),
        text: model::text(&items),
        findings: model::findings(&items, &records, &producer),
        next: model::next(&records),
        artifacts: model::artifacts(&items),
    }
}
