//! A fixed runner check against observations re-derived hourly with Lean.

use crate::{leanrun, script::Scripted, Verdict};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The gate's one program-selection table. All scripted variants are retained.
const PROGRAMS: &[&str] = &[
    "counter.contract",
    "actions/refused-atomic.contract",
    "routes/forged.contract",
    "routes/refused-continuation.contract",
    "timers/after-refused.contract",
    "timers/change-before-press.contract",
    "timers/gated-after.contract",
    "timers/remove-before-press.contract",
    "timers/rename-before-press.contract",
    "timers/wait-idle-order.contract",
    "mutations/then-refused.contract",
    "mutations/then-timer-race.contract",
    "mutations/queue-then.contract",
    "rows/mutation-rows-reset.contract",
    "records/build-copy.contract",
    "components/hidden-resets-state.contract",
    "trace/tasks.contract",
];

const REFRESH: &str = "cargo run -p contract-difftest -- gate --refresh (requires Lean)";

fn record_path() -> PathBuf {
    leanrun::project().join("gate/expectations.json")
}

fn scripts() -> Result<Vec<Scripted>, String> {
    let paths: Vec<_> = PROGRAMS
        .iter()
        .map(|p| leanrun::project().join("corpus").join(p))
        .collect();
    let (scripts, errors) = crate::corpus(&paths)?;
    if !errors.is_empty() || scripts.is_empty() {
        return Err(format!(
            "gate scripts: {errors:?}; fix the selected corpus inputs"
        ));
    }
    Ok(scripts)
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Include source names, contents and absent sidecars, never build products.
fn inputs() -> Result<String, String> {
    fn walk(root: &Path, dir: &Path, files: &mut Vec<String>) -> Result<(), String> {
        for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.is_dir() {
                walk(root, &path, files)?;
            } else {
                files.push(
                    path.strip_prefix(root)
                        .map_err(|e| e.to_string())?
                        .to_string_lossy()
                        .into(),
                );
            }
        }
        Ok(())
    }
    let root = leanrun::project();
    let mut files = vec![
        "Contract.lean".into(),
        "lean-toolchain".into(),
        "lakefile.toml".into(),
        "lake-manifest.json".into(),
    ];
    walk(&root, &root.join("Contract"), &mut files)?;
    walk(&root, &root.join("difftest/src"), &mut files)?;
    for program in PROGRAMS {
        let path = Path::new("corpus").join(program);
        files.push(path.to_string_lossy().into());
        files.push(
            path.with_extension("test.contract")
                .to_string_lossy()
                .into(),
        );
    }
    files.sort();
    let mut digest = Sha256::new();
    for file in files {
        digest.update((file.len() as u64).to_le_bytes());
        digest.update(file.as_bytes());
        match std::fs::read(root.join(&file)) {
            Ok(bytes) => {
                digest.update([1]);
                digest.update((bytes.len() as u64).to_le_bytes());
                digest.update(bytes);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => digest.update([0]),
            Err(e) => return Err(format!("{file}: {e}")),
        }
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn lines(record: &Value) -> Result<Vec<String>, String> {
    record["lean"]
        .as_array()
        .ok_or("missing Lean observation")?
        .iter()
        .map(|l| {
            l.as_str()
                .map(str::to_owned)
                .ok_or("invalid observation line".into())
        })
        .collect()
}

fn validate(s: &Scripted, rust: &[String], lean: &[String]) -> Result<(), String> {
    let plan = crate::compile(&s.case)?;
    crate::expectations_on(s, &plan, rust)?;
    crate::expectations_on(s, &plan, lean)?;
    crate::property_corpus::check(&s.case, rust, false)?;
    crate::property_corpus::check(&s.case, lean, false)?;
    match crate::compare(rust.to_vec(), lean.to_vec()) {
        Verdict::Agree => Ok(()),
        other => Err(format!("{}: {other:?}", s.case.name)),
    }
}

/// The default gate needs no Lean. `--record` verifies a fresh derivation;
/// only explicit `--refresh` replaces the committed recording and its digest.
pub fn run(args: &[String]) -> Result<bool, String> {
    run_at_path(args, &record_path())
}

fn run_at_path(args: &[String], path: &Path) -> Result<bool, String> {
    let (derive, refresh) = match args {
        [] => (false, false),
        [arg] if arg == "--record" => (true, false),
        [arg] if arg == "--refresh" => (true, true),
        _ => return Err("usage: difftest gate [--record | --refresh]".into()),
    };
    let scripts = scripts()?;
    let digest = inputs()?;
    let record = if derive {
        None
    } else {
        let bytes = read_record(path)?;
        check_checksum(path, &bytes)?;
        Some(decode_record(&bytes, &digest)?)
    };
    let mut prepared = Vec::new();
    for s in &scripts {
        prepared.push(crate::prepare(&s.case, 0).map_err(|e| format!("{}: {e:?}", s.case.name))?);
    }
    let observations = if derive {
        leanrun::build()?;
        // Each embedding is named p0 so the same input identity is used by
        // both the recorded check and its re-derivation.
        let mut observations = Vec::new();
        for (i, p) in prepared.iter().enumerate() {
            let dir = crate::work_dir().join("gate-record");
            let output = leanrun::run_module_uncached(
                &leanrun::module(&[crate::clone_case(&p.lean)]),
                &dir,
                &format!("case-{i}"),
            )?;
            if output.first().map(String::as_str) != Some("#case 0") {
                return Err(format!("gate case {i}: missing Lean case marker"));
            }
            observations.push(output[1..].to_vec());
        }
        observations
    } else {
        let record = record.as_ref().expect("loaded recorded observations");
        let cases = record["cases"]
            .as_array()
            .ok_or_else(|| format!("gate record has no cases; run {REFRESH}"))?;
        if cases.len() != scripts.len() {
            return Err(format!("gate case count changed; run {REFRESH}"));
        }
        cases
            .iter()
            .zip(&scripts)
            .zip(&prepared)
            .map(|((r, s), p)| {
                let module = leanrun::module(&[crate::clone_case(&p.lean)]);
                if r["name"] != s.case.name || r["replay"] != hash(module.as_bytes()) {
                    return Err(format!(
                        "{}: gate replay inputs changed; run {REFRESH}",
                        s.case.name
                    ));
                }
                lines(r).map_err(|e| format!("{e}; run {REFRESH}"))
            })
            .collect::<Result<Vec<_>, _>>()?
    };
    for ((s, p), lean) in scripts.iter().zip(&prepared).zip(&observations) {
        validate(s, &p.rust, lean)?;
    }
    if derive {
        let cases: Vec<_> = scripts
            .iter()
            .zip(&prepared)
            .zip(&observations)
            .map(|((s, p), lean)| {
                json!({
                    "name": s.case.name,
                    "replay": hash(leanrun::module(&[crate::clone_case(&p.lean)]).as_bytes()),
                    "lean": lean,
                })
            })
            .collect();
        let record = json!({"version": 2, "inputs": digest, "programs": PROGRAMS, "cases": cases});
        let bytes = format!(
            "{}\n",
            serde_json::to_string(&record).map_err(|e| e.to_string())?
        );
        if refresh {
            write_record(path, bytes.as_bytes())?;
        } else {
            verify_derivation(path, bytes.as_bytes())?;
        }
    }
    println!(
        "difftest gate: {} programs, {} cases agree with {} Lean observations",
        PROGRAMS.len(),
        scripts.len(),
        if derive { "fresh" } else { "recorded" }
    );
    Ok(true)
}

fn read_record(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("gate record: {e}; run {REFRESH}"))
}

fn check_checksum(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let checksum = std::fs::read_to_string(path.with_extension("sha256"))
        .map_err(|e| format!("gate digest: {e}; run {REFRESH}"))?;
    if checksum != format!("{}\n", hash(bytes)) {
        return Err(format!("gate expectations digest changed; run {REFRESH}"));
    }
    Ok(())
}

fn decode_record(bytes: &[u8], digest: &str) -> Result<Value, String> {
    let record: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("gate record: {e}; run {REFRESH}"))?;
    if record["version"] != 2 || record["inputs"] != digest || record["programs"] != json!(PROGRAMS)
    {
        return Err(format!("gate record is stale; run {REFRESH}"));
    }
    Ok(record)
}

fn verify_derivation(path: &Path, derived: &[u8]) -> Result<(), String> {
    if read_record(path)? != derived {
        return Err(format!(
            "gate record differs from fresh Lean derivation; run {REFRESH}"
        ));
    }
    check_checksum(path, derived)
}

fn write_record(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::create_dir_all(path.parent().expect("gate directory")).map_err(|e| e.to_string())?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(temp, path).map_err(|e| e.to_string())?;
    // An interrupted refresh leaves a mismatched digest, which the gate refuses.
    std::fs::write(path.with_extension("sha256"), format!("{}\n", hash(bytes)))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestRecord(PathBuf);

    impl TestRecord {
        fn new() -> Self {
            let dir = crate::work_dir().join(format!(
                "gate-test-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir.join("expectations.json"))
        }
    }

    impl Drop for TestRecord {
        fn drop(&mut self) {
            std::fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn expectation_digest_refuses_edits_and_truncation() {
        let temp = TestRecord::new();
        let bytes = read_record(&record_path()).unwrap();
        write_record(&temp.0, &bytes).unwrap();
        check_checksum(&temp.0, &bytes).unwrap();
        let mut record: Value = serde_json::from_slice(&bytes).unwrap();
        record["cases"][0]["lean"][0] = json!("outcome refused");
        let edited = serde_json::to_vec(&record).unwrap();
        for bad in [&edited[..], &bytes[..bytes.len() / 2]] {
            std::fs::write(&temp.0, bad).unwrap();
            let error = run_at_path(&[], &temp.0).unwrap_err();
            assert!(error.contains("digest changed"), "{error}");
            assert!(error.contains("gate --refresh"), "{error}");
        }
    }

    #[test]
    fn stale_inputs_refuse_with_the_refresh_command() {
        let temp = TestRecord::new();
        let mut record: Value =
            serde_json::from_slice(&read_record(&record_path()).unwrap()).unwrap();
        record["inputs"] = json!("changed input digest");
        write_record(&temp.0, &serde_json::to_vec(&record).unwrap()).unwrap();
        let error = run_at_path(&[], &temp.0).unwrap_err();
        assert!(error.contains("stale"), "{error}");
        assert!(error.contains("gate --refresh"), "{error}");
    }

    #[test]
    #[ignore = "requires the pinned Lean installation"]
    fn hourly_refuses_edited_expectations_without_writing() {
        let temp = TestRecord::new();
        let mut record: Value =
            serde_json::from_slice(&read_record(&record_path()).unwrap()).unwrap();
        record["cases"][0]["lean"][0] = json!("outcome refused");
        let edited = serde_json::to_vec(&record).unwrap();
        // Even a matching digest cannot make an edited observation pass Lean.
        write_record(&temp.0, &edited).unwrap();
        let error = run_at_path(&["--record".into()], &temp.0).unwrap_err();
        assert!(
            error.contains("differs from fresh Lean derivation"),
            "{error}"
        );
        assert!(error.contains("gate --refresh"), "{error}");
        assert_eq!(read_record(&temp.0).unwrap(), edited);
        check_checksum(&temp.0, &edited).unwrap();
    }

    #[test]
    fn hourly_requires_byte_identical_output() {
        let temp = TestRecord::new();
        let bytes = read_record(&record_path()).unwrap();
        write_record(&temp.0, &bytes).unwrap();
        verify_derivation(&temp.0, &bytes).unwrap();
        let mut edited = bytes.clone();
        edited.push(b' ');
        write_record(&temp.0, &edited).unwrap();
        assert!(verify_derivation(&temp.0, &bytes).is_err());
        assert_eq!(read_record(&temp.0).unwrap(), edited);
    }

    #[test]
    fn recorded_gate_detects_changed_and_missing_observations() {
        let record: Value =
            serde_json::from_str(&std::fs::read_to_string(record_path()).unwrap()).unwrap();
        let scripts = scripts().unwrap();
        let script = scripts
            .iter()
            .find(|s| s.case.name.starts_with("corpus/counter.contract:"))
            .unwrap();
        let expected = record["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == script.case.name)
            .unwrap();
        let lean = lines(expected).unwrap();
        let prepared = crate::prepare(&script.case, 0).unwrap_or_else(|v| panic!("{v:?}"));
        validate(script, &prepared.rust, &lean).unwrap();

        let mut changed = prepared.rust.clone();
        let outcome = changed.iter_mut().find(|l| *l == "outcome ok").unwrap();
        *outcome = "outcome refused".into();
        assert!(validate(script, &changed, &lean).is_err());
        assert!(validate(script, &prepared.rust, &lean[..lean.len() - 1]).is_err());
    }
}
