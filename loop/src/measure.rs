//! Processor readings and byte-preserving row updates.
use crate::gate::{build_command, prepare_part_only_builds};
use crate::process::{command_output, shell, Output};
use crate::units::{file_unit, Unit, Units};

const FIELDS: [&str; 5] = ["prepare", "check", "measured_ms", "budget_ms", "readings_ms"];
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

pub(crate) fn reading(
    targets: &crate::hourly::artifacts::Targets,
    unit: &Unit,
    mut execute: impl FnMut(&str, bool, bool) -> Result<Output, String>,
) -> Result<Output, String> {
    let build = build_command(&unit.check);
    let check_steps = if build.as_deref() == Some(&unit.check) {
        Vec::new()
    } else if unit.gate() {
        crate::hourly::artifacts::chained_bun_steps(&unit.check)
            .unwrap_or_else(|| vec![unit.check.clone()])
    } else {
        vec![unit.check.clone()]
    };
    let check_count = check_steps.len();
    let mut cpu = 0;
    let mut elapsed = 0;
    for (step, building, check_step, last) in unit
        .prepare
        .as_deref()
        .map(|s| {
            let building =
                s.split(" && ").any(|p| build_command(p).is_some() || prepare_part_only_builds(p));
            (s.to_owned(), building, false, false)
        })
        .into_iter()
        .chain(build.as_deref().map(|s| (s.to_owned(), true, s == unit.check, s == unit.check)))
        .chain(
            check_steps
                .into_iter()
                .enumerate()
                .map(|(i, s)| (s, false, true, i + 1 == check_count)),
        )
    {
        let mut output = command_output(execute(&step, building, last))?;
        let blocking = unit.gate() && check_step;
        crate::hourly::artifacts::refuse_empty_tests(&step, &mut output, blocking, targets);
        elapsed += output.elapsed_ms;
        if !building {
            cpu += output.cpu_ms;
        }
        output.cpu_ms = cpu;
        output.elapsed_ms = elapsed;
        if last {
            if let Some(ceiling) = unit.max_format_files {
                format_drift(&mut output, ceiling);
            }
        }
        if !output.success || last {
            return Ok(output);
        }
    }
    unreachable!()
}

/// Five fresh readings; all checks must pass before any table is written.
pub fn measure(root: &Path, ids: &[String], check: bool) -> Result<serde_json::Value, String> {
    ids.first().ok_or("measure needs one or more complete row ids")?;
    let units = Units::load_measuring(root)?;
    crate::gate::deps_files(
        &units.build,
        crate::BUILD_FILES,
        Instant::now() + Duration::from_secs(30),
    )?;
    let mut measurements = Vec::new();
    let mut failures = Vec::new();
    let mut files = BTreeMap::new();
    let mut done = std::collections::BTreeSet::new();
    for id in ids {
        let unit = units
            .units
            .iter()
            .find(|u| u.id == *id)
            .ok_or_else(|| format!("{id}: no unit; use the file stem, file#table[index] for a copy row, or default:<package> for an unnamed member"))?;
        if unit.source.is_none() && !check {
            return Err(format!("{id}: implicit package defaults have no file to update; pass --check and declare a row with the readings"));
        }
        if !done.insert((&unit.prepare, &unit.check)) {
            continue;
        }
        let receives = |u: &&Unit| {
            u.prepare == unit.prepare && u.check == unit.check && !u.id.starts_with("default:")
        };
        // Every row that receives the readings must have qualified them: one blocking row
        // makes the shared command run under the blocking environment and completion rules.
        let reader = if unit.source.is_none() {
            unit
        } else {
            units.units.iter().filter(receives).find(|u| u.gate()).unwrap_or(unit)
        };
        let mut readings_ms = Vec::new();
        let mut loads = Vec::new();
        for _ in 0..5 {
            loads.push(crate::process::capture(root, &["uptime"], &[], None)?.trim().to_string());
            let deadline = Instant::now() + Duration::from_secs(1200);
            let output = reading(&units.targets, reader, |step, _, _| {
                if reader.gate() {
                    units.environment.as_ref().unwrap().shell(root, step, deadline)
                } else {
                    shell(root, step, deadline)
                }
            })?;
            readings_ms.push(output.cpu_ms);
            if !output.success {
                let log = crate::process::tail(&output.log, 2000);
                failures.push(format!("{}: unit-failed: {log}", unit.id));
            }
        }
        let measured_ms = *readings_ms.iter().max().unwrap();
        let budget_ms = measured_ms.saturating_mul(2).max(1).div_ceil(100) * 100;
        if unit.source.is_none() {
            measurements.push(serde_json::json!({"unit": unit.id, "readings_ms": readings_ms, "load_before": loads, "measured_ms": measured_ms, "budget_ms": budget_ms}));
            continue;
        }
        for row in units.units.iter().filter(receives) {
            let file = row.source.as_deref().unwrap();
            let at = row.id.strip_prefix(file).and_then(|s| s.strip_prefix('#')).unwrap_or("");
            let raw = std::fs::read_to_string(root.join(file)).map_err(|e| e.to_string())?;
            let doc = files
                .entry(file.to_string())
                .or_insert(raw.parse::<toml_edit::DocumentMut>().map_err(|e| e.to_string())?);
            let mut table = doc.as_item_mut();
            for part in at.split(['.', '[', ']']).filter(|p| !p.is_empty()) {
                table = match part.parse::<usize>() {
                    Ok(i) => table.get_mut(i),
                    Err(_) => table.get_mut(part),
                }
                .ok_or_else(|| format!("{}: row cannot be edited", row.id))?;
            }
            for (key, value) in [("measured_ms", measured_ms), ("budget_ms", budget_ms)] {
                let mut value = toml_edit::value(value as i64);
                if let Some(old) = table.get(key).and_then(toml_edit::Item::as_value) {
                    *value.as_value_mut().unwrap().decor_mut() = old.decor().clone();
                }
                table[key] = value;
            }
            if file_unit(file).is_some() {
                let readings: toml_edit::Array = readings_ms.iter().map(|&ms| ms as i64).collect();
                table["readings_ms"] = toml_edit::value(readings);
                let row = table.as_table_mut().unwrap();
                let rank = |key: &toml_edit::Key| {
                    FIELDS.iter().position(|k| *k == key.get()).unwrap_or(FIELDS.len())
                };
                row.sort_values_by(|a, _, b, _| rank(a).cmp(&rank(b)));
                let first = if row.contains_key("prepare") { "prepare" } else { "check" };
                let mut comments = String::new();
                for field in FIELDS {
                    let Some(mut key) = row.key_mut(field) else { continue };
                    let decor = key.leaf_decor_mut();
                    let prefix = decor.prefix().and_then(|p| p.as_str()).unwrap_or("");
                    comments.push_str(prefix.trim_start_matches('\n'));
                    decor.set_prefix("");
                }
                row.key_mut(first).unwrap().leaf_decor_mut().set_prefix(comments);
            }
            measurements.push(serde_json::json!({"unit": row.id, "readings_ms": readings_ms, "load_before": loads, "measured_ms": measured_ms, "budget_ms": budget_ms}));
        }
    }
    if failures.is_empty() && !check {
        for (file, raw) in &files {
            std::fs::write(root.join(file), raw.to_string()).map_err(|e| e.to_string())?;
        }
    }
    Ok(
        serde_json::json!({"passed": failures.is_empty(), "check": check, "measurements": measurements, "failures": failures}),
    )
}

/// Every declared non-control path prefix, using the gate's selection and command deduplication.
pub fn selections(root: &Path, margin: Option<u64>) -> Result<serde_json::Value, String> {
    selection_report(&mut Units::load(root, None)?, margin)
}

pub(crate) fn selection_report(
    units: &mut Units,
    margin: Option<u64>,
) -> Result<serde_json::Value, String> {
    let margin = margin.unwrap_or(units.selection_margin_ms);
    if !(1..=30000).contains(&margin) {
        return Err("margin must be within 1..30000".into());
    }
    units.selection_margin_ms = margin;
    let mut rows = Vec::new();
    let (_, failures) = units.budget_report_for(Some(&mut rows));
    rows.sort_by(|(a, x, _), (b, y, _)| {
        (std::cmp::Reverse(*x), a).cmp(&(std::cmp::Reverse(*y), b))
    });
    let selections: Vec<_> = rows.into_iter().map(|(path, measured_ms, rows)| {
        serde_json::json!({"path": path, "measured_ms": measured_ms,
            "units": rows.iter().map(|&i| serde_json::json!({"id": units.units[i].id,
                "check": units.units[i].check, "measured_ms": units.units[i].measured_ms})).collect::<Vec<_>>()})
    }).collect();
    Ok(serde_json::json!({"passed": failures.is_empty(), "margin_ms": margin,
        "selections": selections, "failures": failures}))
}

pub(crate) fn format_drift(output: &mut Output, ceiling: usize) {
    let files: std::collections::BTreeSet<_> = output
        .log
        .lines()
        .filter_map(|l| l.strip_prefix("Diff in "))
        .filter_map(|l| l.rsplit_once(':')?.0.rsplit_once(':').map(|p| p.0))
        .collect();
    let count = files.len();
    let valid = !output.timed_out
        && (output.success || output.code == Some(1) && count > 0)
        && !output.log.lines().any(|l| l.starts_with("error") || l.starts_with("Error"));
    output.success = valid && count <= ceiling;
    output.log.push_str(&format!("\nformat-drift: {count} files; ceiling {ceiling}; reduce formatting drift before raising its count"));
}
