//! The compiler's choice program runs in the node's actual committed frame.
use super::*;
use exact_plan::Code;
use exact_runner::vm::Strings;

fn code(v: &Json) -> Result<Code, String> {
    let pair: [u32; 2] =
        serde_json::from_value(v.clone()).map_err(|_| "invalid declaration selection code")?;
    Ok(Code {
        offset: pair[0],
        len: pair[1],
    })
}
pub(super) fn resolve<S: exact_runner::DataSource>(
    runner: &Runner<S>,
    node: Node,
    key: u64,
    table: &crate::SelectionTable,
) -> Result<Option<SelectedDeclaration>, String> {
    let Some(record) = table.selection(key) else {
        return Ok(None);
    };
    let program = table
        .selection_program()?
        .ok_or("missing development selection program")?;
    let strings = Strings::new(&program);
    let eval = |code: Code| {
        runner
            .read_at(node, |env| {
                let mut env = exact_runner::vm::Env {
                    plan: &program,
                    strings: &strings,
                    ..*env
                };
                env.demand = None;
                exact_runner::vm::eval(program.code(code), &env, &[])
                    .map(|v| v.value)
                    .map_err(|e| format!("{e:?}"))
            })
            .ok_or("no committed frame for declaration selection")?
    };
    let candidates: Vec<StyleRange> =
        serde_json::from_value(record["candidates"].clone()).map_err(|e| e.to_string())?;
    let chosen = eval(code(&record["winner"])?)?;
    let winner = match chosen {
        exact_plan::Value::Option(None) => None,
        v => Some(
            v.as_number()
                .filter(|n| *n >= 0.0 && n.fract() == 0.0 && *n < (candidates.len() as f64))
                .ok_or("invalid winning declaration; rebuild development sites")?
                as usize,
        ),
    };
    let guards = record["guards"]
        .as_array()
        .filter(|g| g.len() == candidates.len())
        .ok_or("missing declaration guards; rebuild development sites")?;
    for (i, guard) in guards.iter().enumerate() {
        if winner.is_none() || winner == Some(i) {
            let active = eval(code(guard)?)?
                .as_bool()
                .ok_or("declaration guard is not boolean")?;
            if active != (winner == Some(i)) {
                return Err(
                    "losing declaration claimed as winner; rebuild development sites".into(),
                );
            }
        }
    }
    let mut inputs = vec![];
    for i in record["inputs"]
        .as_array()
        .ok_or("missing selection inputs")?
    {
        let c = code(&i["code"])?;
        let value = eval(c)?
            .as_bool()
            .ok_or("selection condition is not boolean")?;
        let reads = crate::SelectionTable::selection_reads(&program, c)?;
        inputs.push(match i["name"].as_str() {
            Some(name) => SelectionInput::State {
                name: name.into(),
                value,
                reads,
            },
            None => SelectionInput::Condition { value, reads },
        });
    }
    Ok(Some(SelectedDeclaration {
        candidates,
        winner,
        inputs,
    }))
}
