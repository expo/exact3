//! Build-time bake and first-frame layout lint (LLP 1004 D4, LLP 1017 P1d).

use crate::{activities, layout, midi, surface, BakeError, DataSource, LINT_VIEWPORT};
use exact_engine_api::host_seams::deps::{Deps, Input, Reads};
use exact_engine_api::host_seams::machine::Instruction;
use exact_engine_api::host_seams::site_index::SiteIndex;
use exact_engine_api::host_seams::web_runtime::{WebDom, WebError, WebNodeRef, WebRunner};
use exact_engine_api::host_seams::{
    canvas_performance, delivery, midi as midi_seams, page, resource_placeholder, surface_record,
    time, transport, viewport, vm, Answer, DataError, Page, Store, Target, Viewport,
};
use exact_plan::builder::PlanBuilder;
use exact_plan::{Opcode, Plan, ResourcesId, Value};
use exact_scene_schema::dom::{PropValue, ViewId};
use exact_scene_schema::{NodeType, PropId};
use exact_style_api::css::{Dimension, Display, Overflow};
use std::collections::HashSet;

struct BakeData<D> {
    plan: Plan,
    inner: D,
    store_readers: HashSet<usize>,
    entropy_readers: HashSet<usize>,
    deferred: HashSet<usize>,
    bake_warnings: Vec<String>,
    fatal: Option<(String, DataError)>,
}

impl<D: DataSource> BakeData<D> {
    fn new(plan: Plan, inner: D) -> Self {
        Self {
            plan,
            inner,
            store_readers: HashSet::new(),
            entropy_readers: HashSet::new(),
            deferred: HashSet::new(),
            bake_warnings: Vec::new(),
            fatal: None,
        }
    }

    fn runner_owned(&self, i: usize, source: &str) -> Option<Result<Answer, DataError>> {
        let row = &self.plan.resources[i];
        let ty = self.plan.type_(row.ty);
        let record_of = |get: &dyn Fn(&str) -> Value| -> Value {
            let fields = ty
                .fields
                .iter()
                .map(|f| get(self.plan.str(self.plan.field(f).name)))
                .collect();
            Value::record(fields)
        };
        match source {
            s if s == page::SOURCE => {
                let p = Page::default();
                Some(Ok(Answer::Now(record_of(&|name| {
                    p.field(name).unwrap_or(Value::Unit)
                }))))
            }
            s if s == transport::SOURCE => {
                let tr = transport::Transport::new(&self.plan);
                let ans = tr.answer();
                Some(Ok(Answer::Now(record_of(&|name| {
                    ans.field(name).unwrap_or(Value::Unit)
                }))))
            }
            s if s == midi_seams::SOURCE => {
                let m = midi_seams::Midi::new(vec![], false);
                Some(Ok(Answer::Now(record_of(&|name| {
                    m.field(name, &[], 0.0).unwrap_or(Value::Unit)
                }))))
            }
            "exactActivities" => Some(Ok(Answer::Now(record_of(&|name| match name {
                "activities" => Value::list(vec![]),
                "frequentPushesEnabled" | "linked" => Value::Bool(false),
                _ => Value::Unit,
            })))),
            s if s == surface_record::SOURCE => Some(
                surface_record::decode(&self.plan, row.ty, None)
                    .map(Answer::Now)
                    .map_err(DataError::Unavailable),
            ),
            s if s == canvas_performance::SOURCE => Some(Ok(Answer::Now(
                exact_engine_api::host_seams::zero(&self.plan, row.ty).unwrap_or(Value::Unit),
            ))),
            _ => None,
        }
    }
}

impl<D: DataSource> DataSource for BakeData<D> {
    fn app_id(&self) -> &str {
        self.inner.app_id()
    }

    fn grants(&self) -> &str {
        self.inner.grants()
    }

    fn ready(&self) -> bool {
        self.inner.ready()
    }

    fn query(&mut self, source: &str, args: &[Value]) -> Result<Value, DataError> {
        self.inner.query(source, args)
    }

    fn answer_for(
        &mut self,
        target: Target,
        store: &mut Store,
        source: &str,
        args: &[Value],
    ) -> Result<Answer, DataError> {
        let idx = match target {
            Target::Resource(i) => Some(i),
            _ => None,
        };
        if let Some(i) = idx {
            if let Some(owned) = self.runner_owned(i, source) {
                return owned;
            }
        }
        let reads_before = store.reads();
        let draws_before = store.entropy_draws();
        let result = self.inner.answer_for(target, store, source, args);
        if let Some(i) = idx {
            if store.reads() > reads_before {
                self.store_readers.insert(i);
            }
            if store.entropy_draws() > draws_before {
                self.entropy_readers.insert(i);
            }
            if let Err(ref err) = result {
                let row = &self.plan.resources[i];
                let res_name = self.plan.str(row.name).to_owned();
                let has_placeholder = resource_placeholder(&self.plan, row, &[], false).is_some()
                    || row.placeholder.is_some();
                match err {
                    DataError::DeferredAtBake { message, warning } => {
                        if *warning {
                            let msg = format!(
                                "warning [deferred-at-bake] resource `{res_name}`: {message}; \
                                 keeping its placeholder until launch, where this option is refused"
                            );
                            if !self.bake_warnings.contains(&msg) {
                                self.bake_warnings.push(msg);
                            }
                        }
                        self.deferred.insert(i);
                        if !has_placeholder && self.fatal.is_none() {
                            self.fatal = Some((res_name, err.clone()));
                        }
                    }
                    DataError::Unavailable(m) if m == "storage is unavailable during bake" => {
                        if self.fatal.is_none() {
                            self.fatal = Some((res_name, err.clone()));
                        }
                    }
                    other => {
                        if !has_placeholder && self.fatal.is_none() {
                            self.fatal = Some((res_name, other.clone()));
                        }
                    }
                }
            }
        }
        result
    }
}

/// Boot the plan once against `data` and write every resource's boot value
/// into the plan as compiled data. The result still validates and its bytes
/// are a pure function of (source, data).
pub fn bake<D: DataSource>(plan: Plan, data: D) -> Result<Plan, BakeError> {
    bake_with_warnings(plan, data).map(|(plan, _)| plan)
}

/// Bake the first frame and retain warnings about calls deferred until launch.
pub fn bake_with_warnings<D: DataSource>(
    mut plan: Plan,
    data: D,
) -> Result<(Plan, Vec<String>), BakeError> {
    if plan.app_id.is_empty() {
        plan.app_id = data.app_id().to_string();
    } else if !data.app_id().is_empty() && plan.app_id != data.app_id() {
        return Err(BakeError::Runner(WebError::Plan(format!(
            "plan app_id `{}` disagrees with data source app_id `{}`",
            plan.app_id,
            data.app_id()
        ))));
    }
    let runner = first_frame(&plan, data, true)?;
    let mut b = PlanBuilder::from_plan(plan.clone());
    let checkpoint = runner.document_checkpoint("/");
    let pending: HashSet<String> = checkpoint
        .pending
        .into_iter()
        .chain(runner.in_flight().into_iter().map(|(n, _)| n))
        .collect();
    let answers: std::collections::HashMap<String, (Vec<Value>, Value)> = checkpoint
        .answers
        .into_iter()
        .map(|(name, _, args, val)| (name, (args, val)))
        .collect();
    let dated = resources_reading_clock(&plan);
    let bake_data = runner.data();
    for i in 0..plan.resources.len() {
        if plan.resources[i].each.len != 0 {
            continue;
        }
        let name = plan.str(plan.resources[i].name).to_string();
        if bake_data.store_readers.contains(&i) {
            b.set_resource_reader(ResourcesId(i as u32), true);
        }
        if pending.contains(&name)
            || bake_data.deferred.contains(&i)
            || runner.resource_is_placeholder(&name)
            || bake_data.entropy_readers.contains(&i)
            || dated.get(i) == Some(&true)
        {
            continue;
        }
        if let Some((args, val)) = answers.get(&name) {
            b.set_resource_initial(ResourcesId(i as u32), val);
            b.set_resource_initial_args(ResourcesId(i as u32), args);
        }
    }
    let warnings = bake_data.bake_warnings.clone();
    b.finish()
        .map(|plan| (plan, warnings))
        .map_err(|e| BakeError::Runner(WebError::Plan(e.to_string())))
}

/// The bake's refusals for a build that does not bake — the web's JS target (LLP 1071).
pub fn check(plan: &Plan) -> Result<(), BakeError> {
    struct Unanswered;
    impl DataSource for Unanswered {
        fn ready(&self) -> bool {
            false
        }
        fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
            Err(DataError::Unavailable(format!(
                "{source} answers in the page, not at build"
            )))
        }
    }
    match first_frame(plan, Unanswered, false) {
        Err(BakeError::Runner(WebError::Data {
            error: DataError::Unavailable(_),
            ..
        }))
        | Ok(_) => Ok(()),
        Err(refused) => Err(refused),
    }
}

fn first_frame<D: DataSource>(
    plan: &Plan,
    data: D,
    answered: bool,
) -> Result<WebRunner<BakeData<D>>, BakeError> {
    if plan.kernel_schema_digest != exact_scene_schema::SCHEMA_DIGEST {
        return Err(BakeError::Runner(WebError::Plan(format!(
            "kernel schema digest mismatch: plan has {:#018x}, expected {:#018x}",
            plan.kernel_schema_digest,
            exact_scene_schema::SCHEMA_DIGEST
        ))));
    }
    fact_shape(
        plan,
        midi_seams::SOURCE,
        midi_seams::FIELDS,
        "bake-midi-field",
    )?;
    midi::shape(plan)?;
    fact_shape(
        plan,
        "exactActivities",
        &["activities", "frequentPushesEnabled", "linked"],
        "bake-activities-field",
    )?;
    activities::shape(plan)?;
    fact_shape(
        plan,
        delivery::SOURCE,
        &delivery::FIELDS,
        "bake-delivery-field",
    )?;
    fact_shape(
        plan,
        viewport::SOURCE,
        viewport::FIELDS,
        "bake-viewport-field",
    )?;
    fact_shape(plan, page::SOURCE, page::FIELDS, "bake-page-field")?;
    fact_shape(
        plan,
        transport::SOURCE,
        transport::FIELDS,
        "bake-transport-field",
    )?;
    surface::shape(plan)?;
    let runner = WebRunner::boot(
        plan.clone(),
        BakeData::new(plan.clone(), data),
        WebDom::with_monospace(),
        Viewport::sized(LINT_VIEWPORT.0 as f64, LINT_VIEWPORT.1 as f64),
        "/",
    )?;
    if let Some((resource, error)) = runner.data().fatal.clone() {
        return Err(BakeError::Runner(WebError::Data { resource, error }));
    }
    if let Some(line) = runner.journal().find(|l| l.contains(" trapped Trap(")) {
        let site = line
            .split("(site ")
            .nth(1)
            .and_then(|s| s.split(')').next());
        return Err(BakeError::Lint {
            id: "bake-binding-trap",
            message: line.to_string(),
            site: site.and_then(|s| s.parse().ok()).map(exact_plan::NodesId),
        });
    }
    lint(&runner, answered)?;
    Ok(runner)
}

fn fact_shape(
    plan: &Plan,
    source: &str,
    fields: &[&str],
    id: &'static str,
) -> Result<(), BakeError> {
    for row in plan.resources.iter() {
        if plan.str(row.source) != source {
            continue;
        }
        let name = plan.str(row.name);
        let ty = plan.type_(row.ty);
        if ty.kind != exact_plan::TypeKind::Record {
            return Err(BakeError::Lint {
                site: None,
                id,
                message: format!(
                    "`resource {name} = {source}()` must be `as shape` a record of {}",
                    fields.join(", ")
                ),
            });
        }
        for f in ty.fields.iter() {
            let field = plan.str(plan.field(f).name);
            if !fields.contains(&field) {
                return Err(BakeError::Lint {
                    site: None,
                    id,
                    message: format!(
                        "`{name}` declares `{field}`, which {source} does not answer; it answers {}",
                        fields.join(", ")
                    ),
                });
            }
        }
    }
    Ok(())
}

fn lint<D: DataSource>(runner: &WebRunner<D>, answered: bool) -> Result<(), BakeError> {
    let (w, h) = LINT_VIEWPORT;
    let dom = runner.kernel();
    let mut frames = std::collections::HashMap::new();
    for root in runner.roots() {
        let site = runner.site_of(root).map(|(site, _)| site);
        let root_frames = layout::compute_layout(dom, root, w, h).map_err(|e| BakeError::Lint {
            site,
            id: "bake-layout",
            message: format!("the first frame does not lay out: {e:?}"),
        })?;
        frames.extend(root_frames);
    }
    let mut order: Vec<ViewId> = Vec::new();
    let mut walk: Vec<ViewId> = runner.roots().into_iter().rev().collect();
    while let Some(id) = walk.pop() {
        order.push(id);
        if let Some(n) = dom.node(id) {
            for &c in n.child_ids().iter().rev() {
                walk.push(c);
            }
        }
    }
    for id in order {
        let Some(node) = dom.node(id) else {
            continue;
        };
        let frame = frames.get(&id).copied().unwrap_or_default();
        let test_id = node.props.iter().find_map(|(pid, v)| match v {
            PropValue::Str(s) if pid.name() == "testId" => Some(s.to_string()),
            _ => None,
        });
        let at = match &test_id {
            Some(t) => format!("`{}` testId=\"{t}\"", node.node_type.name()),
            None => format!("`{}` #{}", node.node_type.name(), node.id),
        };
        match node.node_type {
            NodeType::ScrollView | NodeType::List if answered => {
                if node.node_type == NodeType::List
                    && !node.props.iter().any(|(pid, value)| {
                        pid == PropId::Virtualized && matches!(value, PropValue::Bool(true))
                    })
                {
                    continue;
                }
                let s = node.style;
                if matches!(s.overflow_y, Overflow::Hidden) {
                    continue;
                }
                let unbounded = matches!(s.height, Dimension::Auto)
                    && matches!(s.max_height, Dimension::Auto)
                    && s.flex_grow == 0.0;
                if !unbounded {
                    continue;
                }
                let extent = node
                    .children()
                    .iter()
                    .filter_map(|c| frames.get(c))
                    .map(|c| c.y + c.height - frame.y)
                    .fold(0.0f32, f32::max);
                let bottom_padding = match s.padding_bottom {
                    Dimension::Points(p) => p,
                    _ => 0.0,
                };
                if extent > 0.0 && (frame.height - (extent + bottom_padding)).abs() < 0.5 {
                    return Err(BakeError::Lint {
                        site: runner.site_of(node.id).map(|(site, _)| site),
                        id: "bake-scroll-unbounded",
                        message: format!(
                            "{at} is exactly as tall as its children ({:.0} pt) at {w:.0}×{h:.0} and nothing bounds it, so it grows with its content and never scrolls — give it a `height`, `max-height`, or `flex`",
                            frame.height
                        ),
                    });
                }
            }
            NodeType::Pressable | NodeType::Control
                if node.node_type == NodeType::Pressable
                    || node.props.str(PropId::Type) == Some("button") =>
            {
                if hidden(dom, &node) {
                    continue;
                }
                if frame.width > 0.0 && frame.height > 0.0 {
                    continue;
                }
                if (!answered && !has_zero_dimension(&node)) || in_placeholder(dom, &node) {
                    continue;
                }
                let mut stack = node.children();
                let mut replaced = false;
                while let Some(cid) = stack.pop() {
                    if let Some(c) = dom.node(cid) {
                        if matches!(c.node_type, NodeType::Image | NodeType::Canvas) {
                            replaced = true;
                            break;
                        }
                        stack.extend(c.children());
                    }
                }
                if !replaced {
                    return Err(BakeError::Lint {
                        site: runner.site_of(node.id).map(|(site, _)| site),
                        id: "bake-zero-size",
                        message: format!(
                            "{at} has zero area ({:.0}×{:.0}) at {w:.0}×{h:.0}, so nothing can press it — give it children or a size",
                            frame.width, frame.height
                        ),
                    });
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn in_placeholder(dom: &WebDom, node: &WebNodeRef<'_>) -> bool {
    let mut at = Some(node.id);
    while let Some(n) = at.and_then(|id| dom.node(id)) {
        if n.props.str(PropId::NavigationSplit) == Some("placeholder") {
            return true;
        }
        at = n.parent;
    }
    false
}

fn has_zero_dimension(node: &WebNodeRef<'_>) -> bool {
    let zero = |d: &Dimension| matches!(d, Dimension::Points(p) if *p == 0.0);
    zero(&node.style.width) || zero(&node.style.height)
}

fn hidden(dom: &WebDom, node: &WebNodeRef<'_>) -> bool {
    let mut at = Some(node.id);
    while let Some(n) = at.and_then(|id| dom.node(id)) {
        if matches!(n.style.display, Display::None) {
            return true;
        }
        at = n.parent;
    }
    false
}

struct Dated {
    slots: Vec<bool>,
    derives: Vec<bool>,
    resources: Vec<bool>,
}

impl Dated {
    fn reads(&self, inputs: &[Input]) -> bool {
        inputs.iter().any(|input| match *input {
            Input::Slot(s) => self.slots.get(s).copied().unwrap_or(false),
            Input::Derive(d) => self.derives.get(d).copied().unwrap_or(false),
            Input::Resource(r) | Input::PendingResource(r) | Input::FailedResource(r) => {
                self.resources.get(r).copied().unwrap_or(false)
            }
            _ => false,
        })
    }

    fn load(&self, i: &Instruction) -> bool {
        let x = i.args[0] as usize;
        let row = match i.op {
            Opcode::LoadSlot => &self.slots,
            Opcode::LoadDerive => &self.derives,
            Opcode::LoadResource
            | Opcode::PendingResource
            | Opcode::FailedResource
            | Opcode::FailureResource => &self.resources,
            _ => return false,
        };
        row.get(x).copied().unwrap_or(false)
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

fn resources_reading_clock(plan: &Plan) -> Vec<bool> {
    let sites = SiteIndex::new(plan);
    let deps = Deps::new::<false>(plan, &sites);
    let collect = |reads: &Reads| deps.inputs(reads).collect::<Vec<_>>();
    let derives: Vec<Vec<Input>> = deps.derives.iter().map(collect).collect();
    let resources: Vec<Vec<Input>> = plan
        .resources
        .iter()
        .map(|row| {
            row.args
                .iter()
                .flat_map(|arg| collect(&deps.reads_of(plan, plan.arg(arg).expr)))
                .collect()
        })
        .collect();
    let slots: Vec<Vec<Input>> = plan
        .slots
        .iter()
        .map(|row| collect(&deps.reads_of(plan, row.init)))
        .collect();
    let actions: Vec<Vec<Instruction>> = plan
        .actions
        .iter()
        .map(|a| {
            vm::instructions(plan.read_code(plan.code(a.body)).0)
                .map_while(Result::ok)
                .collect()
        })
        .collect();
    let mut dated = Dated {
        slots: vec![false; plan.slots.len()],
        derives: vec![false; plan.derives.len()],
        resources: (0..plan.resources.len())
            .map(|r| plan.str(plan.resources[r].source) == time::SOURCE)
            .collect(),
    };
    loop {
        let mut changed = false;
        for (d, inputs) in derives.iter().enumerate() {
            if !dated.derives[d] && dated.reads(inputs) {
                changed |= Dated::mark(&mut dated.derives, d);
            }
        }
        for (r, inputs) in resources.iter().enumerate() {
            if !dated.resources[r] && dated.reads(inputs) {
                changed |= Dated::mark(&mut dated.resources, r);
            }
        }
        for (s, inputs) in slots.iter().enumerate() {
            if !dated.slots[s] && dated.reads(inputs) {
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
    let is_placeholder = |i: usize| {
        plan.resources
            .iter()
            .any(|r| r.placeholder.is_some_and(|p| p.0 as usize == i))
    };
    (0..plan.resources.len())
        .map(|r| !is_placeholder(r) && dated.reads(&resources[r]))
        .collect()
}

fn writes_dated(dated: &mut Dated, body: &[Instruction]) -> bool {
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

fn join(body: &[Instruction], at: usize, target: usize) -> usize {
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
