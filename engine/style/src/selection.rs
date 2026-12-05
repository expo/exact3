//! The compiler's choice program runs against the core engine's committed state.
use super::*;
use exact_core_engine::{CoreEngine, DataPath};
use exact_engine_api::host_seams::held::Held;
use exact_engine_api::host_seams::vm::{self, Column};
use exact_plan::Code;

fn code(v: &Json) -> Result<Code, String> {
    let pair: [u32; 2] =
        serde_json::from_value(v.clone()).map_err(|_| "invalid declaration selection code")?;
    Ok(Code {
        offset: pair[0],
        len: pair[1],
    })
}

pub(super) fn resolve<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>(
    engine: &CoreEngine<DATA, EDITS, ROUTES, SELECT>,
    key: u64,
    table: &crate::SelectionTable,
) -> Result<Option<SelectedDeclaration>, String>
where
    CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
{
    let Some(record) = table.selection(key) else {
        return Ok(None);
    };
    let program = table
        .selection_program()?
        .ok_or("missing development selection program")?;
    let session = engine
        .session()
        .ok_or("open the app before resolving declaration selection")?;
    let plan = engine.plan();
    let slots: Vec<exact_plan::Value> = (0..plan.slots.len())
        .map(|i| {
            session
                .slot(exact_plan::SlotsId(i as u32))
                .cloned()
                .unwrap_or(exact_plan::Value::Unit)
        })
        .collect();
    let derives: Vec<Option<exact_plan::Value>> = (0..plan.derives.len())
        .map(|i| session.derive(exact_plan::DerivesId(i as u32)).cloned())
        .collect();
    let resources: Vec<Option<Held>> = (0..plan.resources.len())
        .map(|i| engine.resource_value(i).cloned().map(Held::new))
        .collect();
    let strings = vm::Strings::new(&program);
    let eval = |code: Code| -> Result<exact_plan::Value, String> {
        let env = vm::Env {
            demand: None,
            plan: &program,
            strings: &strings,
            router: None,
            format: None,
            geometry: None,
            slots: &slots,
            derives: &derives,
            resources: Column::from(&resources),
            params: &[],
            frames: &[],
            now_ms: session.now(),
            pending_resources: Column::from(&[][..]),
            current_resources: Column::from(&[][..]),
            failed_resources: Column::from(&[][..]),
            failed_why: Column::from(&[][..]),
            pending_mutations: &[],
            failed_mutations: &[],
            store_dependent_derives: &[],
            store_dependent_resources: Column::from(&[][..]),
        };
        vm::eval(program.code(code), &env, &[])
            .map(|v| v.value)
            .map_err(|e| format!("{e:?}"))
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
