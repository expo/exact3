//! Pure plan-inspection predicates over `exact-plan`, `exact-scene-schema`, and
//! `exact-style-api` (LLP 1210.000 D1: zero `exact-engine-interim` or `exact-kernel`
//! build-time dependency in `exact-apple-tool`).

use exact_plan::bytes::Reader;
use exact_plan::collection::CollectionPlan;
use exact_plan::{
    BindingKind, Code, EventKind, MutationMode, Opcode, Operand, Plan, Stdlib, StrId,
};
use exact_scene_schema::{NodeType, PropId};
use exact_style_api::StyleId;

/// Whether a plan's list link also requires the seek driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ListLink {
    seek: bool,
}

impl ListLink {
    pub(crate) fn has_seek(&self) -> bool {
        self.seek
    }
}

/// Optional engine links required by a compiled plan, shaped to match `apple/link_table.rs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RequiredLinks {
    pub requests: Option<()>,
    pub transport: Option<()>,
    pub router: Option<()>,
    pub lists: Option<ListLink>,
    pub canvas: Option<()>,
    pub format: Option<()>,
    pub geometry: Option<()>,
    pub surface_answer: Option<()>,
    pub keyframes: Option<()>,
    pub components: Option<()>,
}

fn decode_instruction(r: &mut Reader<'_>) -> Result<(Opcode, [u64; 3]), ()> {
    let op = Opcode::from_wire(r.u8().map_err(|_| ())?).ok_or(())?;
    let mut args = [0u64; 3];
    for (i, operand) in op.operands().iter().enumerate() {
        match operand {
            Operand::U8 | Operand::Enum(_) => args[i] = u64::from(r.u8().map_err(|_| ())?),
            Operand::U16 => args[i] = u64::from(r.u16().map_err(|_| ())?),
            Operand::U32 | Operand::Str | Operand::Idx(_) => {
                args[i] = u64::from(r.u32().map_err(|_| ())?)
            }
            Operand::F64 => {
                let _ = r.f64().map_err(|_| ())?;
            }
        }
    }
    Ok((op, args))
}

fn instructions(code: &[u8]) -> impl Iterator<Item = Result<(Opcode, [u64; 3]), ()>> + '_ {
    let mut r = Reader::new(code);
    let mut failed = false;
    std::iter::from_fn(move || {
        if failed || r.is_empty() {
            return None;
        }
        let next = decode_instruction(&mut r);
        failed = next.is_err();
        Some(next)
    })
}

fn required_stdlib_capability(f: Stdlib, plan: &Plan) -> Option<&'static str> {
    use Stdlib::*;
    match f {
        FormatTime if plan.format.is_none() => None,
        FormatTime | FormatDate | FormatNumber | ToFixed | FormatDecimal | FormatDay => {
            Some("format")
        }
        Frame | Measure | RangeFrame | ElementFromPoint | ElementsFromPoint | QuerySelectorAll => {
            Some("geometry")
        }
        _ => None,
    }
}

fn scan_code_unit(
    plan: &Plan,
    code: Code,
    format: &mut bool,
    geometry: &mut bool,
    seek: &mut bool,
) {
    for (op, args) in instructions(plan.code(code)).flatten() {
        if op == Opcode::Command
            && plan.strings.get(args[0] as usize).is_some()
            && plan.str(StrId(args[0] as u32)) == "scrollIntoView"
            && args[1] == 7
        {
            *seek = true;
        }
        if op != Opcode::Call {
            continue;
        }
        match Stdlib::from_wire(args[0] as u8).and_then(|f| required_stdlib_capability(f, plan)) {
            Some("format") => *format = true,
            Some("geometry") => *geometry = true,
            _ => {}
        }
    }
}

impl RequiredLinks {
    pub(crate) fn for_plan(plan: &Plan) -> Self {
        let has_node = |kind: NodeType| plan.nodes.iter().any(|n| n.node_type == kind as u8);
        let (mut format, mut geometry, mut seek) = (plan.format.is_some(), false, false);
        plan.each_code(&mut |code| {
            scan_code_unit(plan, code, &mut format, &mut geometry, &mut seek);
        });
        let lists = has_node(NodeType::List);
        if lists && !seek {
            let mut group = false;
            let mut handle = false;
            for b in plan.bindings.iter() {
                if b.kind == BindingKind::Prop {
                    group |= b.id == PropId::ReorderGroup as u16;
                    handle |= b.id == PropId::ReorderFor as u16;
                }
            }
            seek = group && handle;
        }
        let transport = !plan.sequences.is_empty()
            || plan
                .resources
                .iter()
                .any(|r| plan.str(r.source) == "exactTransport");
        let requests = !plan.sources.is_empty()
            || !plan.fetches.is_empty()
            || !plan.mutations.is_empty()
            || !plan.resources.is_empty();
        let surface_answer = plan
            .resources
            .iter()
            .any(|r| plan.str(r.source) == "exactSurface");
        Self {
            requests: requests.then_some(()),
            transport: transport.then_some(()),
            router: plan.router.is_some().then_some(()),
            lists: lists.then_some(ListLink { seek }),
            canvas: has_node(NodeType::Canvas).then_some(()),
            format: format.then_some(()),
            geometry: geometry.then_some(()),
            surface_answer: surface_answer.then_some(()),
            keyframes: (!plan.keyframes.is_empty()).then_some(()),
            components: (!plan.component_defs.is_empty()).then_some(()),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_bytes(bytes: &[u8]) -> Result<Self, String> {
        let plan = Plan::decode(bytes).map_err(|e| e.to_string())?;
        Ok(Self::for_plan(&plan))
    }

    pub(crate) fn for_collection(collection: &CollectionPlan) -> Self {
        let plan = collection.plan();
        let mut required = Self::for_plan(plan);
        let mut format = required.format.is_some();
        let mut geometry = required.geometry.is_some();
        let mut seek = required.lists.is_some_and(|l| l.seek);
        for site in &collection.declaration().sites {
            scan_code_unit(plan, site.argument, &mut format, &mut geometry, &mut seek);
        }
        required.format = format.then_some(());
        required.geometry = geometry.then_some(());
        if let Some(lists) = &mut required.lists {
            lists.seek |= seek;
        }
        required
    }
}

/// Sources declared by a plan that no `fetches` or `modules` row answers and the runner does not own.
pub(crate) fn app_sources(bytes: &[u8]) -> Result<Vec<String>, String> {
    let plan = Plan::decode(bytes).map_err(|e| e.to_string())?;
    Ok(plan
        .sources
        .iter()
        .map(|s| plan.str(s.name))
        .filter(|n| {
            plan.fetch_named(n).is_none()
                && plan.module_named(n).is_none()
                && !exact_plan::runner_owned_source(n)
        })
        .map(String::from)
        .collect())
}

/// Select the native dialog action carrier from executable plan rows.
pub(crate) fn dialog_commands_required(plan: &Plan) -> bool {
    let mut required = false;
    plan.each_code(&mut |code| {
        required |= instructions(plan.code(code)).flatten().any(|(op, args)| {
            op == Opcode::Command
                && plan.strings.get(args[0] as usize).is_some()
                && match plan.str(StrId(args[0] as u32)) {
                    "showModal" => true,
                    "close" => args[1] != 0,
                    _ => false,
                }
        });
    });
    required
}

/// Select the Back reader from the route plan's authored bindings.
pub(crate) fn back_guards_required(plan: &Plan) -> bool {
    plan.router.is_some()
        && plan.bindings.iter().any(|binding| {
            if binding.kind != BindingKind::Prop || binding.id != PropId::NavigationBack as u16 {
                return false;
            }
            let (code, _) = plan.read_code(plan.code(binding.expr));
            match code {
                [op, a, b, c, d, ret]
                    if *op == Opcode::Str as u8 && *ret == Opcode::Return as u8 =>
                {
                    !plan
                        .str(StrId(u32::from_le_bytes([*a, *b, *c, *d])))
                        .is_empty()
                }
                _ => true,
            }
        })
}

fn constant_str<'a>(plan: &'a Plan, code: &[u8]) -> Option<&'a str> {
    let (bytes, _) = plan.read_code(code);
    match bytes {
        [op, a, b, c, d, ret] if *op == Opcode::Str as u8 && *ret == Opcode::Return as u8 => {
            let id = u32::from_le_bytes([*a, *b, *c, *d]);
            plan.strings.get(id as usize).map(|_| plan.str(StrId(id)))
        }
        _ => None,
    }
}

fn uses_midi(plan: &Plan) -> bool {
    let mut runs_midi = false;
    plan.each_code(&mut |code| {
        runs_midi |= instructions(plan.read_code(plan.code(code)).0).any(|i| {
            i.is_ok_and(|(op, args)| {
                op == Opcode::Command
                    && plan.strings.get(args[0] as usize).is_some_and(|_| {
                        matches!(
                            plan.str(StrId(args[0] as u32)),
                            "sendMIDI" | "requestMIDIAccess"
                        )
                    })
            })
        });
    });
    plan.resources
        .iter()
        .any(|r| plan.str(r.source) == "exactMIDI")
        || runs_midi
        || plan.nodes.iter().any(|n| {
            n.handlers
                .iter()
                .any(|h| plan.handler(h).event == EventKind::Midimessage)
        })
        || plan.sequences.iter().any(|q| {
            constant_str(plan, plan.code(q.clock_out)) != Some("")
                || constant_str(plan, plan.code(q.clock)) != Some("")
        })
}

/// True only when no input, reply or frame can ever make this plan report a due time.
pub(crate) fn never_wakes(plan: &Plan) -> bool {
    let fetched = |name| plan.fetch_named(name).is_some();
    let activity_send = |name| matches!(name, "startActivity" | "updateActivity" | "endActivity");
    let quiet_read =
        |name| fetched(name) || (exact_plan::runner_owned_source(name) && !activity_send(name));

    plan.timers.is_empty()
        && plan
            .mutations
            .iter()
            .all(|row| row.then.is_none() && row.mode != MutationMode::Queue)
        && plan.module_events.is_empty()
        && plan.tools.is_empty()
        && plan.modules.is_empty()
        && plan.views.is_empty()
        && plan.hatches.is_empty()
        && plan.sources.iter().all(|row| {
            let name = plan.str(row.name);
            fetched(name) || exact_plan::runner_owned_source(name)
        })
        && plan
            .resources
            .iter()
            .all(|row| !row.reader && quiet_read(plan.str(row.source)))
        && plan.actions.iter().all(|row| {
            instructions(plan.code(row.body)).all(|ins| {
                ins.is_ok_and(|(op, args)| {
                    op != Opcode::Send || {
                        let name = plan.str(StrId(args[1] as u32));
                        fetched(name) || activity_send(name)
                    }
                })
            })
        })
        && plan.bindings.iter().all(|row| match row.kind {
            BindingKind::Prop => !matches!(
                PropId::from_wire(row.id),
                Some(PropId::ReorderFor | PropId::Datetime | PropId::Start | PropId::End)
            ),
            BindingKind::Style => !matches!(
                StyleId::from_bit(u32::from(row.id)),
                Some(StyleId::Transition | StyleId::Animation)
            ),
        })
        && plan.sequences.is_empty()
        && !uses_midi(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_matches_interim(label: &str, plan: &Plan) {
        let bytes = plan.encode();
        assert_eq!(
            app_sources(&bytes).unwrap(),
            exact_engine_interim::Interim::app_sources(&bytes).unwrap(),
            "{label}: app_sources"
        );
        assert_eq!(
            dialog_commands_required(plan),
            exact_engine_interim::dialog_commands_required(plan),
            "{label}: dialog_commands_required"
        );
        assert_eq!(
            back_guards_required(plan),
            exact_engine_interim::back_guards_required(plan),
            "{label}: back_guards_required"
        );
        assert_eq!(
            never_wakes(plan),
            exact_engine_interim::never_wakes(plan),
            "{label}: never_wakes"
        );
        let ours = RequiredLinks::for_plan(plan);
        let theirs = exact_engine_interim::Interim::required_links(&bytes).unwrap();
        assert_eq!(
            ours.requests.is_some(),
            theirs.requests.is_some(),
            "{label}: requests"
        );
        assert_eq!(
            ours.transport.is_some(),
            theirs.runner.transport.is_some(),
            "{label}: transport"
        );
        assert_eq!(
            ours.router.is_some(),
            theirs.router.is_some(),
            "{label}: router"
        );
        assert_eq!(
            ours.lists.is_some(),
            theirs.runner.lists.is_some(),
            "{label}: lists"
        );
        assert_eq!(
            ours.lists.is_some_and(|l| l.has_seek()),
            theirs.runner.lists.is_some_and(|l| l.has_seek()),
            "{label}: list_seek"
        );
        assert_eq!(
            ours.canvas.is_some(),
            theirs.runner.canvas.is_some(),
            "{label}: canvas"
        );
        assert_eq!(
            ours.format.is_some(),
            theirs.runner.format.is_some(),
            "{label}: format"
        );
        assert_eq!(
            ours.geometry.is_some(),
            theirs.runner.geometry.is_some(),
            "{label}: geometry"
        );
        assert_eq!(
            ours.surface_answer.is_some(),
            theirs.runner.surface_answer.is_some(),
            "{label}: surface_answer"
        );
        assert_eq!(
            ours.keyframes.is_some(),
            theirs.runner.keyframes.is_some(),
            "{label}: keyframes"
        );
        assert_eq!(
            ours.components.is_some(),
            theirs.runner.components.is_some(),
            "{label}: components"
        );
    }

    #[test]
    fn pure_plan_predicates_match_interim_across_corpus() {
        let root = crate::root();
        for rel in [
            "apps/hello/app.contract",
            "apps/notes/app.contract",
            "apps/shop/app.contract",
            "apps/navigation-forms/app.contract",
            "apple/tool/tests/navigation_forms/dialog_commands.contract",
        ] {
            let plan =
                contract::compile_path(&root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e:?}"));
            assert_matches_interim(rel, &plan);
        }
        let guard = contract::compile(include_str!(
            "../tests/navigation_forms/guard_only.contract"
        ))
        .unwrap();
        assert_matches_interim("guard_only", &guard);
        assert!(back_guards_required(&guard));
        let timer = contract::compile(
            "component App\n  state n = 0\n  action tick\n    n = n + 1\n  task first mount\n    after(5, tick)\n  view\n    text `${n}`\n",
        )
        .unwrap();
        assert_matches_interim("timer", &timer);
        assert!(!never_wakes(&timer));
    }
}
