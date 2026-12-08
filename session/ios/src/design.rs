//! Fold a checked design over the launched plan, without lowering app logic.
use exact_plan::Plan;
use exact_session_host::BuildInput;
use std::{fs, path::Path};

#[cfg(test)]
pub fn prepare(
    bundle: &Path,
    source: &Path,
    current: Option<&str>,
    name: &str,
    value: &str,
) -> Result<(String, Option<Vec<u8>>, Option<BuildInput>), String> {
    prepare_with_overlays(
        &contract::CompileOverlays::default(),
        bundle,
        source,
        current,
        name,
        value,
    )
}

pub fn prepare_with_overlays(
    overlays: &contract::CompileOverlays,
    bundle: &Path,
    source: &Path,
    current: Option<&str>,
    name: &str,
    value: &str,
) -> Result<(String, Option<Vec<u8>>, Option<BuildInput>), String> {
    let missing = || format!("set-token {name}: add app.forma or select a design in app.json.");
    let design = contract::design_path(source).ok_or_else(missing)?;
    let before = match current {
        Some(text) => text.to_owned(),
        None => fs::read_to_string(&design).map_err(|error| {
            let app = source.parent().expect("private app directory");
            exact_session::edit::input_refusal(app, Some("iOS"), &design, &error.to_string())
                .message()
                .to_owned()
        })?,
    };
    let mut ctx = overlays.to_ctx();
    let params = ctx.params_of(source);
    if params.failed {
        if let Err(error) = ctx.compile_path(source) {
            let app = source.parent().expect("private app directory");
            return Err(
                exact_session::edit::compile_refusal(error, app, Some("iOS"))
                    .message()
                    .to_owned(),
            );
        }
        return Err("restore the launched source before editing its design".into());
    }
    let vocab = contract_lower::forma_vocab();
    let refused = |errors: Vec<exact_forma::Diagnostic>| {
        errors
            .into_iter()
            .map(|error| error.message)
            .collect::<Vec<_>>()
            .join("\n")
    };
    let names = exact_forma::EditNames::parse(&before, &vocab).map_err(refused)?;
    let op = names
        .resolve(name)
        .and_then(|target| target.set(value))
        .map_err(refused)?;
    let edited = exact_forma::apply_all_with(
        &before,
        &[op],
        &vocab,
        &params.folds(&design.to_string_lossy()),
    )
    .map_err(|e| format!("{name}: {e:?}; use the declaration's kind"))?;
    let fold = |text: &str| {
        contract::forma_params::fold_with(
            text,
            &params,
            &contract_lower::forma_vocab(),
            Some(&design.to_string_lossy()),
        )
        .map(|(fold, _)| fold)
        .map_err(|e| format!("{name}: {e:?}; repair the design"))
    };
    let previous = fold(&before)?;
    let fold = fold(&edited.text)?;
    let changed = (before != edited.text).then(|| {
        let range = match edited.inverse.as_slice() {
            [exact_forma::Op::Restore { line, lines, .. }] => lines.last().map(|last| {
                [
                    *line,
                    1,
                    *line + lines.len() as u32 - 1,
                    last.len() as u32 + 1,
                ]
            }),
            _ => None,
        };
        BuildInput {
            file: design
                .strip_prefix(source.parent().expect("app directory"))
                .unwrap_or(&design)
                .to_string_lossy()
                .into_owned(),
            range,
        }
    });
    if fold.tokens == previous.tokens {
        return Ok((edited.text, None, changed));
    }
    let original = Plan::decode(&fs::read(bundle.join("hello.plan")).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    // Other kinds, axes, synthetic expressions and scheme adaptation need the build's lowering.
    if fold.tuples != 1
        || original.theme.is_empty()
        || original.theme.iter().any(|row| {
            row.kind != 0
                || row.slices.len != 0
                || !fold.tokens.iter().any(|t| {
                    t.name == original.str(row.name)
                        && t.fixed
                        && t.kind == exact_forma::Kind::Color
                })
        })
    {
        return Ok((edited.text, None, changed));
    }
    let mut plan = original.clone();
    let mut values = std::collections::BTreeMap::new();
    let mut moved = false;
    for row in &original.theme {
        let token = fold
            .tokens
            .iter()
            .find(|t| t.name == original.str(row.name))
            .ok_or("missing folded token")?;
        moved |= previous
            .tokens
            .iter()
            .find(|t| t.name == token.name)
            .is_none_or(|old| old.values != token.values);
        let value = token.values[0].css();
        if values
            .insert(row.value.0, value.clone())
            .is_some_and(|old| old != value)
        {
            return Ok((edited.text, None, changed));
        }
    }
    if !moved {
        return Ok((edited.text, None, changed));
    }
    for (id, value) in values {
        plan.strings.set(id as usize, value);
    }
    if plan.structure() != original.structure() {
        return Ok((edited.text, None, changed));
    }
    Ok((edited.text, Some(plan.encode()), changed))
}

#[cfg(test)]
#[path = "../tests/support/design.rs"]
mod tests;
