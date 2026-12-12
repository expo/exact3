//! Host-owned synchronous fact answers and clock-reading dataflow for build-time baking.
use super::BakeRunError;
use exact_data_seam::DataError;
use exact_plan::{Code, Opcode, Plan, TypeKind, Value};
use exact_plan_analysis::{
    canvas_performance, delivery, midi, page, surface_record, transport, viewport,
};
use std::collections::BTreeMap;

#[allow(clippy::too_many_arguments)]
pub(super) fn host_fact_answer(
    plan: &Plan,
    index: usize,
    source: &str,
    args: &[Value],
    vp: viewport::Viewport,
    epoch_at_zero: f64,
    utc_offset: f64,
    root_font_size: f32,
    resolved_locale: &str,
    grants: &str,
) -> Result<Option<Value>, BakeRunError> {
    let row = &plan.resources[index];
    let resource = plan.str(row.name).to_string();
    let err = |error| BakeRunError::Data {
        resource: resource.clone(),
        error,
    };
    let require_no_args = |src: &str| {
        if !args.is_empty() {
            Err(err(DataError::BadArguments(format!(
                "{src} takes no arguments"
            ))))
        } else {
            Ok(())
        }
    };
    let ty = plan.type_(row.ty);
    match source {
        "exactTime" => {
            require_no_args(source)?;
            if ty.kind != TypeKind::Record {
                return Err(err(DataError::Unavailable(format!(
                    "{source} answers a record; this one is declared `{}`",
                    plan.str(ty.name)
                ))));
            }
            let mut fields = Vec::with_capacity(ty.fields.len as usize);
            for f in ty.fields.iter() {
                let name = plan.str(plan.field(f).name);
                let v = match name {
                    "epochAtZero" => Value::Number(epoch_at_zero),
                    "utcOffset" => Value::Number(utc_offset),
                    "locale" => Value::str("en-US"),
                    "formatLocale" => Value::str("en-US"),
                    "resolvedLocale" => Value::str(resolved_locale),
                    "timeZone" => Value::str("UTC"),
                    "seed" => Value::Number(0.0),
                    _ => {
                        return Err(err(DataError::Unavailable(format!(
                            "{source} has no field `{name}`"
                        ))))
                    }
                };
                fields.push(v);
            }
            Ok(Some(Value::record(fields)))
        }
        s if s == viewport::SOURCE => {
            require_no_args(source)?;
            if ty.kind != TypeKind::Record {
                return Err(err(DataError::Unavailable(format!(
                    "{source} answers a record; this one is declared `{}`",
                    plan.str(ty.name)
                ))));
            }
            let default_page = page::Page::default();
            let a11y = root_font_size >= 21.0;
            let mut fields = Vec::with_capacity(ty.fields.len as usize);
            for f in ty.fields.iter() {
                let field = plan.field(f);
                let name = plan.str(field.name);
                let v = match name {
                    "safeAreaTop" | "safeAreaRight" | "safeAreaBottom" | "safeAreaLeft" => {
                        Some(Value::Number(0.0))
                    }
                    "segments" => Some(Value::list(Vec::new())),
                    "gpuTier" => Some(Value::str(default_page.gpu_tier())),
                    "accessibilityTextSize" => {
                        if plan.type_(field.ty).kind == TypeKind::Number {
                            Some(Value::Number(f64::from(root_font_size) / 16.0))
                        } else {
                            Some(Value::Bool(a11y))
                        }
                    }
                    other => vp.field(other),
                };
                match v {
                    Some(v) => fields.push(v),
                    None => {
                        return Err(err(DataError::Unavailable(format!(
                            "{source} has no field `{name}`"
                        ))))
                    }
                }
            }
            Ok(Some(Value::record(fields)))
        }
        s if s == delivery::SOURCE => {
            require_no_args(source)?;
            let d = delivery::Delivery::default();
            let mut fields = Vec::with_capacity(ty.fields.len as usize);
            for f in ty.fields.iter() {
                let name = plan.str(plan.field(f).name);
                let v = d.field(name).ok_or_else(|| {
                    err(DataError::Unavailable(format!(
                        "{source} has no field `{name}`"
                    )))
                })?;
                fields.push(v);
            }
            Ok(Some(Value::record(fields)))
        }
        s if s == page::SOURCE => {
            require_no_args(source)?;
            let p = page::Page::default();
            let mut fields = Vec::with_capacity(ty.fields.len as usize);
            for f in ty.fields.iter() {
                let name = plan.str(plan.field(f).name);
                let v = if name == "name" {
                    Some(Value::str(""))
                } else {
                    p.field(name)
                };
                match v {
                    Some(v) => fields.push(v),
                    None => {
                        return Err(err(DataError::Unavailable(format!(
                            "{source} has no field `{name}`"
                        ))))
                    }
                }
            }
            Ok(Some(Value::record(fields)))
        }
        "exactActivities" => {
            require_no_args(source)?;
            if ty.kind != TypeKind::Record {
                return Err(err(DataError::Unavailable(format!(
                    "{source} answers a record"
                ))));
            }
            let mut fields = Vec::with_capacity(ty.fields.len as usize);
            for f in ty.fields.iter() {
                let name = plan.str(plan.field(f).name);
                let v = match name {
                    "activities" => Value::list(Vec::new()),
                    "frequentPushesEnabled" | "linked" => Value::Bool(false),
                    _ => {
                        return Err(err(DataError::Unavailable(format!(
                            "{source} has no field `{name}`"
                        ))))
                    }
                };
                fields.push(v);
            }
            Ok(Some(Value::record(fields)))
        }
        s if s == transport::SOURCE => {
            require_no_args(source)?;
            let mut fields = Vec::with_capacity(ty.fields.len as usize);
            for f in ty.fields.iter() {
                let name = plan.str(plan.field(f).name);
                let v = match name {
                    "state" => Value::str("stopped"),
                    "reason" | "clock" => Value::str(""),
                    "bpm" | "anchorAt" | "anchorBeat" => Value::Number(0.0),
                    _ => {
                        return Err(err(DataError::Unavailable(format!(
                            "{source} has no field `{name}`"
                        ))))
                    }
                };
                fields.push(v);
            }
            Ok(Some(Value::record(fields)))
        }
        s if s == midi::SOURCE => {
            require_no_args(source)?;
            let access = if grants.lines().any(|l| l.trim() == "device.midi") {
                "granted"
            } else {
                "denied"
            };
            let mut fields = Vec::with_capacity(ty.fields.len as usize);
            for f in ty.fields.iter() {
                let name = plan.str(plan.field(f).name);
                let v = match name {
                    "state" => Value::str(access),
                    "inputs" | "outputs" | "sent" => Value::list(Vec::new()),
                    _ => {
                        return Err(err(DataError::Unavailable(format!(
                            "{source} has no field `{name}`"
                        ))))
                    }
                };
                fields.push(v);
            }
            Ok(Some(Value::record(fields)))
        }
        s if s == surface_record::SOURCE => {
            let empty = BTreeMap::new();
            let v = surface_record::answer(plan, &empty, index).map_err(err)?;
            Ok(Some(v))
        }
        s if s == canvas_performance::SOURCE => {
            canvas_performance::validate(plan, row.ty)
                .map_err(|msg| err(DataError::Unavailable(msg)))?;
            let empty = BTreeMap::new();
            let v = surface_record::answer(plan, &empty, index).map_err(err)?;
            Ok(Some(v))
        }
        _ => Ok(None),
    }
}

/// Static dataflow analysis matching `runner/src/runner/dated.rs`.
pub(super) fn resources_reading_clock(plan: &Plan, is_placeholder: &[bool]) -> Vec<bool> {
    #[derive(Clone, Copy)]
    enum Ref {
        Slot(usize),
        Derive(usize),
        Resource(usize),
    }
    fn code_refs(plan: &Plan, code: Code) -> Vec<Ref> {
        let mut out = Vec::new();
        for inst in exact_plan::bytecode::instructions(plan.code(code)).flatten() {
            let x = inst.args[0] as usize;
            match inst.op {
                Opcode::LoadSlot => out.push(Ref::Slot(x)),
                Opcode::LoadDerive => out.push(Ref::Derive(x)),
                Opcode::LoadResource
                | Opcode::PendingResource
                | Opcode::FailedResource
                | Opcode::CurrentResource
                | Opcode::HasMoreResource
                | Opcode::CappedResource
                | Opcode::PendingMoreResource
                | Opcode::FailedMoreResource
                | Opcode::FailureMoreResource
                | Opcode::FailureResource => out.push(Ref::Resource(x)),
                _ => {}
            }
        }
        out
    }
    struct Dated {
        slots: Vec<bool>,
        derives: Vec<bool>,
        resources: Vec<bool>,
    }
    impl Dated {
        fn reads(&self, refs: &[Ref]) -> bool {
            refs.iter().any(|r| match *r {
                Ref::Slot(s) => self.slots.get(s).copied().unwrap_or(false),
                Ref::Derive(d) => self.derives.get(d).copied().unwrap_or(false),
                Ref::Resource(r) => self.resources.get(r).copied().unwrap_or(false),
            })
        }
        fn load(&self, i: &exact_plan::bytecode::Instruction) -> bool {
            let x = i.args[0] as usize;
            match i.op {
                Opcode::LoadSlot => self.slots.get(x).copied().unwrap_or(false),
                Opcode::LoadDerive => self.derives.get(x).copied().unwrap_or(false),
                Opcode::LoadResource
                | Opcode::PendingResource
                | Opcode::FailedResource
                | Opcode::CurrentResource
                | Opcode::HasMoreResource
                | Opcode::CappedResource
                | Opcode::PendingMoreResource
                | Opcode::FailedMoreResource
                | Opcode::FailureMoreResource
                | Opcode::FailureResource => self.resources.get(x).copied().unwrap_or(false),
                _ => false,
            }
        }
        fn mark(row: &mut [bool], i: usize) -> bool {
            match row.get_mut(i) {
                Some(held) if !*held => {
                    *held = true;
                    true
                }
                _ => false,
            }
        }
    }
    fn join(body: &[exact_plan::bytecode::Instruction], at: usize, target: usize) -> usize {
        let first_else = body[at..]
            .iter()
            .position(|i| i.pc >= target)
            .map(|k| at + k);
        match first_else.and_then(|k| k.checked_sub(1)).map(|k| &body[k]) {
            Some(jump) if jump.op == Opcode::Jump && jump.args[0] as usize > target => {
                jump.args[0] as usize
            }
            _ => target,
        }
    }
    fn writes_dated(dated: &mut Dated, body: &[exact_plan::bytecode::Instruction]) -> bool {
        let mut changed = false;
        let (mut statement, mut local) = (false, false);
        let mut branches: Vec<usize> = Vec::new();
        for (n, i) in body.iter().enumerate() {
            branches.retain(|&end| i.pc < end);
            let decided = !branches.is_empty();
            match i.op {
                Opcode::LoadLocal => statement |= local,
                Opcode::JumpIfFalse | Opcode::JumpIfNone if statement => {
                    branches.push(join(body, n, i.args[0] as usize));
                }
                Opcode::BindLocal => {
                    local |= statement || decided;
                    statement = false;
                }
                Opcode::StoreSlot => {
                    if statement || decided {
                        changed |= Dated::mark(&mut dated.slots, i.args[0] as usize);
                    }
                    statement = false;
                }
                Opcode::Send | Opcode::Command | Opcode::Refresh | Opcode::Pop => statement = false,
                _ => statement |= dated.load(i),
            }
        }
        changed
    }

    let derives: Vec<Vec<Ref>> = plan
        .derives
        .iter()
        .map(|d| code_refs(plan, d.body))
        .collect();
    let resources: Vec<Vec<Ref>> = plan
        .resources
        .iter()
        .map(|row| {
            row.args
                .iter()
                .flat_map(|arg| code_refs(plan, plan.arg(arg).expr))
                .collect()
        })
        .collect();
    let slots: Vec<Vec<Ref>> = plan
        .slots
        .iter()
        .map(|row| code_refs(plan, row.init))
        .collect();
    let actions: Vec<Vec<exact_plan::bytecode::Instruction>> = plan
        .actions
        .iter()
        .map(|a| {
            exact_plan::bytecode::instructions(plan.code(a.body))
                .map_while(Result::ok)
                .collect()
        })
        .collect();
    let mut dated = Dated {
        slots: vec![false; plan.slots.len()],
        derives: vec![false; plan.derives.len()],
        resources: plan
            .resources
            .iter()
            .map(|r| plan.str(r.source) == "exactTime")
            .collect(),
    };
    loop {
        let mut changed = false;
        for (d, refs) in derives.iter().enumerate() {
            if !dated.derives[d] && dated.reads(refs) {
                changed |= Dated::mark(&mut dated.derives, d);
            }
        }
        for (r, refs) in resources.iter().enumerate() {
            if !dated.resources[r] && dated.reads(refs) {
                changed |= Dated::mark(&mut dated.resources, r);
            }
        }
        for (s, refs) in slots.iter().enumerate() {
            if !dated.slots[s] && dated.reads(refs) {
                changed |= Dated::mark(&mut dated.slots, s);
            }
        }
        for body in &actions {
            changed |= writes_dated(&mut dated, body);
        }
        if !changed {
            break;
        }
    }
    (0..plan.resources.len())
        .map(|r| !is_placeholder.get(r).copied().unwrap_or(false) && dated.reads(&resources[r]))
        .collect()
}
