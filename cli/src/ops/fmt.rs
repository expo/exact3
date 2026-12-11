//! `exact fmt`: Contract Slate v1 formatter (`LLP 1248` D1–D2).

use exact_diag::{ids, revision, Applicability, Diagnostic, FileEdit, Fix, Range, Replacement};
use exact_op::{Outcome, Request};
use serde_json::json;

pub fn run(request: &Request) -> Outcome {
    let target = request.target.as_deref().unwrap_or("app.contract");
    let path = request.cwd.join(target);
    let src = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            return Outcome::refused(vec![Diagnostic::new(
                ids::CLI_INTERNAL,
                format!("cannot read `{target}`: {e}"),
            )]);
        }
    };
    let canonical = request.flag("canonical");
    let formatted = if canonical {
        contract_syntax::fmt::format_canonical(&src)
    } else {
        contract_syntax::fmt::format(&src)
    };
    let formatted = match formatted {
        Ok(out) => out,
        Err(err) => {
            let mut diag =
                Diagnostic::new(ids::CHECK_FINDING, format!("[{}] {}", err.id, err.message))
                    .actual(format!("[{}]", err.id));
            if let Some((start, end)) = contract::edits::span_byte_range(&src, err.span) {
                diag = diag.range(Range::in_text(target, &src, start, end));
            }
            let mut out = Outcome::new(
                json!({ "file": target, "changed": false, "formatted": null }),
                err.to_string(),
            );
            out.findings.push(diag);
            return out;
        }
    };
    let changed = formatted != src;
    if request.flag("check") {
        let mut out = Outcome::new(
            json!({ "file": target, "changed": changed, "formatted": null }),
            if changed {
                format!("{target}: needs formatting")
            } else {
                format!("{target}: formatted")
            },
        );
        if changed {
            let cmd = if canonical {
                format!("exact fmt --canonical {target}")
            } else {
                format!("exact fmt {target}")
            };
            let diag = Diagnostic::new(
                ids::FMT_UNFORMATTED,
                format!("`{target}` is not formatted; run `{cmd}`"),
            )
            .range(Range::in_text(target, &src, 0, src.len()))
            .fix(Fix::edit(
                format!("Format `{target}`"),
                Applicability::MachineApplicable,
                vec![FileEdit {
                    file: target.to_string(),
                    revision: revision(src.as_bytes()),
                    replacements: vec![Replacement {
                        start: 0,
                        end: src.len(),
                        text: formatted,
                    }],
                }],
            ));
            out.findings.push(diag);
        }
        return out;
    }
    if request.flag("stdout") {
        return Outcome::new(
            json!({ "file": target, "changed": changed, "formatted": formatted }),
            formatted,
        );
    }
    if changed {
        if let Err(e) = write_atomic_source(&path, formatted.as_bytes()) {
            return Outcome::refused(vec![Diagnostic::new(
                ids::CLI_INTERNAL,
                format!("cannot write `{target}`: {e}"),
            )]);
        }
    }
    Outcome::new(
        json!({ "file": target, "changed": changed, "formatted": null }),
        if changed {
            format!("formatted {target}")
        } else {
            format!("{target}: unchanged")
        },
    )
}

fn write_atomic_source(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::fs::OpenOptions;
    use std::io::Write as _;

    let meta = std::fs::metadata(path)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut temp_path = None;
    let mut temp_file = None;
    for n in 0..1000u32 {
        let candidate =
            path.with_file_name(format!(".{name}.exact-fmt.{}.{n}", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => {
                temp_path = Some(candidate);
                temp_file = Some(f);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let (Some(tmp_path), Some(mut file)) = (temp_path, temp_file) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "every temporary name beside target is taken",
        ));
    };
    let write_res = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.set_permissions(meta.permissions())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp_path, path)
    })();
    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    write_res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomic_source_replaces_file_and_leaves_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("app.contract");
        std::fs::write(&target, "old\n").unwrap();
        write_atomic_source(&target, b"new\n").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new\n");
        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(entries.len(), 1);
    }
}
