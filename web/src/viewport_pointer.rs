//! Primary pointer presentation is a stylesheet; executable reads use the viewport carrier.
use crate::{plan::Plan, projection::styles};
use exact_kernel::{NodeType, PropId, StyleId};
use exact_plan::asm::Asm;
use exact_plan::{ArmsId, BindingKind, Code, NodesId, Opcode as Op, RegionKind, TypeKind, Value};
use exact_runner::{held::Held, vm, Pointer};
use std::collections::{BTreeMap, BTreeSet};

const POINTERS: [Pointer; 3] = [Pointer::Fine, Pointer::Coarse, Pointer::None];
type Choices = [Value; POINTERS.len()];

pub(crate) fn declared(plan: &exact_plan::Plan) -> bool {
    plan.resources.iter().any(|row| field(plan, row).is_some())
}

fn field(plan: &exact_plan::Plan, row: &exact_plan::ResourcesRow) -> Option<usize> {
    let ty = plan.type_(row.ty);
    if plan.str(row.source) != exact_runner::viewport::SOURCE || ty.kind != TypeKind::Record {
        return None;
    }
    ty.fields
        .iter()
        .position(|id| plan.str(plan.field(id).name) == "pointer")
}

#[derive(Default)]
pub(crate) struct Sheet {
    nodes: BTreeSet<u32>,
    bindings: BTreeSet<u32>,
    styles: BTreeSet<(u32, StyleId)>,
    pub css: String,
}

impl Sheet {
    pub fn marks(&self, site: u32) -> bool {
        self.nodes.contains(&site)
    }

    pub fn binding(&self, id: u32) -> bool {
        self.bindings.contains(&id)
    }

    pub fn style(&self, site: u32, id: StyleId) -> bool {
        self.styles.contains(&(site, id))
    }

    fn style_rules(&mut self, site: u32, values: [String; 3]) {
        if values[1] == values[0] && values[2] == values[0] {
            return;
        }
        use std::fmt::Write;
        self.nodes.insert(site);
        let selector = format!("[data-exact-pointer=\"{site}\"]");
        let values = values.map(|value| value.replace('<', "\\3c "));
        // This is the authored value. The inline box and control defaults
        // still apply to properties outside this binding.
        write!(self.css, "{selector}{{{}!important}}", values[0]).unwrap();
        for (pointer, value) in POINTERS.iter().skip(1).zip(&values[1..]) {
            if *value != values[0] {
                write!(
                    self.css,
                    "@media (pointer: {}){{{selector}{{{value}!important}}}}",
                    pointer.keyword()
                )
                .unwrap();
            }
        }
    }

    fn hide(&mut self, site: u32, hidden: [bool; 3]) {
        use std::fmt::Write;
        let queries = POINTERS
            .iter()
            .zip(hidden)
            .filter(|(_, hidden)| *hidden)
            .map(|(pointer, _)| format!("(pointer: {})", pointer.keyword()))
            .collect::<Vec<_>>();
        if !queries.is_empty() {
            self.nodes.insert(site);
            write!(
                self.css,
                "@media {}{{[data-exact-pointer=\"{site}\"]{{display:none!important}}}}",
                queries.join(",")
            )
            .unwrap();
        }
    }
}

struct Inputs<'a> {
    plan: &'a exact_plan::Plan,
    strings: vm::Strings,
    fields: Vec<Option<usize>>,
    resources: [Vec<Option<Held>>; 3],
    derives: [Vec<Option<Value>>; 3],
}

impl<'a> Inputs<'a> {
    fn new(plan: &'a exact_plan::Plan) -> Self {
        let fields = plan
            .resources
            .iter()
            .map(|row| {
                if plan.type_(row.ty).fields.iter().all(|id| {
                    crate::resource::sources::viewport_field(plan.str(plan.field(id).name))
                }) && row.gate.is_empty()
                    && row.args.is_empty()
                    && row.each.is_empty()
                    && !row.keep
                    && !row.reader
                    && row.initial.len == 0
                    && !crate::resource::sources::viewport_placeholder(row)
                {
                    field(plan, row)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        let resources = POINTERS.map(|pointer| {
            fields
                .iter()
                .zip(&plan.resources)
                .map(|(index, row)| {
                    let index = (*index)?;
                    let mut values = vec![Value::Unit; plan.type_(row.ty).fields.len as usize];
                    values[index] = Value::str(pointer.keyword());
                    Some(Held::new(Value::record(values)))
                })
                .collect()
        });
        Self {
            plan,
            strings: vm::intern(plan),
            fields,
            resources,
            derives: std::array::from_fn(|_| Vec::new()),
        }
    }

    // Only expressions whose external inputs are pointer reads can be run in
    // this build-time environment. The interpreter owns equality and branches.
    fn read(&self, code: Code) -> Option<Choices> {
        let mut instructions = vm::instructions(self.plan.code(code));
        let mut pointer = false;
        while let Some(instruction) = instructions.next() {
            let instruction = instruction.ok()?;
            let id = instruction.args[0] as usize;
            match instruction.op {
                Op::LoadResource => {
                    let field = instructions.next()?.ok()?;
                    if field.op != Op::Field || self.fields[id] != Some(field.args[0] as usize) {
                        return None;
                    }
                    pointer = true;
                }
                Op::LoadDerive if matches!(self.derives[0].get(id), Some(Some(_))) => {
                    pointer = true
                }
                Op::Bool
                | Op::Number
                | Op::Str
                | Op::Eq
                | Op::Ne
                | Op::Not
                | Op::Jump
                | Op::JumpIfFalse
                | Op::Return => {}
                _ => return None,
            }
        }
        if !pointer {
            return None;
        }
        let evaluate = |index: usize| {
            let env = vm::Env {
                demand: None,
                plan: self.plan,
                strings: &self.strings,
                router: None,
                lists: None,
                format: None,
                geometry: None,
                slots: &[],
                derives: &self.derives[index],
                resources: self.resources[index].as_slice().into(),
                params: &[],
                frames: &[],
                now_ms: 0.,
                pending_resources: (&[][..]).into(),
                current_resources: (&[][..]).into(),
                failed_resources: (&[][..]).into(),
                failed_why: (&[][..]).into(),
                pending_mutations: &[],
                failed_mutations: &[],
                store_dependent_derives: &[],
                store_dependent_resources: (&[][..]).into(),
            };
            Some(vm::eval(self.plan.code(code), &env, &[]).ok()?.value)
        };
        Some([evaluate(0)?, evaluate(1)?, evaluate(2)?])
    }
}

fn literal(plan: &exact_plan::Plan, overlay: &mut crate::plan::WebOverlay, value: &Value) -> Code {
    let mut asm = Asm::new();
    match value {
        Value::Number(n) => asm.number(*n),
        Value::Bool(b) => asm.bool(*b),
        value => {
            let name = value
                .as_str()
                .expect("a pointer presentation uses a scalar");
            let id = overlay.intern(plan, name);
            asm.str(id)
        }
    };
    asm.op(Op::Return, &[]);
    overlay.push_code(plan, &asm.finish())
}

pub(crate) fn lower(plan: &exact_plan::Plan) -> (Sheet, crate::plan::WebOverlay) {
    let mut sheet = Sheet::default();
    let mut overlay = crate::plan::WebOverlay::default();
    if !declared(plan) {
        return (sheet, overlay);
    }
    let view = Plan::new(plan);
    let mut inputs = Inputs::new(plan);
    for row in &plan.derives {
        let choices = row.owner.is_none().then(|| inputs.read(row.body)).flatten();
        for (index, values) in inputs.derives.iter_mut().enumerate() {
            values.push(choices.as_ref().map(|choices| choices[index].clone()));
        }
    }

    let mut replacements = Vec::new();
    for (site, node) in plan.nodes.iter().enumerate() {
        for id in node.bindings.iter() {
            let binding = plan.binding(id);
            if binding.kind != BindingKind::Style || !binding.written {
                continue;
            }
            let Some(style) = StyleId::from_bit(binding.id as u32) else {
                continue;
            };
            if !styles::STYLES.iter().any(|(id, ..)| *id == style)
                || style == StyleId::TextColor && !plan.axes.is_empty()
            {
                continue;
            }
            let Some(values) = inputs.read(binding.expr) else {
                continue;
            };
            let render = |value: &Value| {
                let mut patch = exact_kernel::StyleProps::default();
                let (applied, names) = exact_kernel::style::theme::recorded(|| {
                    exact_runner::bridge::set_binding_style(&mut patch, &binding, value, plan)
                });
                // Compound declarations and themed values keep their original lowering.
                applied.ok()?;
                if !names.is_empty() || styles::root_value(&patch) || styles::paired_shadow(&patch)
                {
                    return None;
                }
                let text = styles::declaration(&patch, style, &view).ok()?;
                let text = text.strip_suffix(';')?;
                (!text.contains(';')).then(|| text.to_owned())
            };
            let [Some(fine), Some(coarse), Some(none)] = values.each_ref().map(render) else {
                continue;
            };
            let site = site as u32;
            if fine != coarse || fine != none {
                sheet.style_rules(site, [fine, coarse, none]);
                sheet.bindings.insert(id.0);
                sheet.styles.insert((site, style));
            }
            replacements.push((id, values[0].clone()));
        }
    }

    let mut visibility = Vec::new();
    let mut hidden_sites = BTreeMap::<u32, [bool; 3]>::new();
    for (id, region) in plan.regions.iter().enumerate() {
        if region.kind != RegionKind::When {
            continue;
        }
        let Some([Value::Bool(fine), Value::Bool(coarse), Value::Bool(none)]) =
            inputs.read(region.subject)
        else {
            continue;
        };
        let &[a, b] = view.region_arms(exact_plan::RegionsId(id as u32)) else {
            continue;
        };
        let branches = [a, b].map(|arm| {
            let mut roots = Vec::new();
            passive(&view, &inputs, &sheet, arm, None, Some(&mut roots)).then_some(roots)
        });
        if let [Some(then), Some(otherwise)] = branches {
            let move_else = (!otherwise.is_empty()).then_some(b);
            for (branch, sites) in [then, otherwise].into_iter().enumerate() {
                let hidden = [fine, coarse, none].map(|value| value != (branch == 0));
                for site in sites {
                    let combined = hidden_sites.entry(site).or_default();
                    for (result, hide) in combined.iter_mut().zip(hidden) {
                        *result |= hide;
                    }
                }
            }
            visibility.push((id, move_else));
        }
    }
    for (site, hidden) in hidden_sites {
        sheet.hide(site, hidden);
    }

    let [baked, ..] = inputs.derives;
    if replacements.is_empty() && visibility.is_empty() {
        return (sheet, overlay);
    }
    for (binding, value) in replacements {
        let code = literal(plan, &mut overlay, &value);
        let mut row = plan.binding(binding);
        row.expr = code;
        overlay.binding_overrides.insert(binding.0, row);
    }
    if !visibility.is_empty() {
        mount_visible_arms(plan, &mut overlay, visibility);
    }
    bake_unused_derives(plan, &mut overlay, baked);
    (sheet, overlay)
}

// Holding an invisible branch in the DOM is safe only for presentation
// without local state, events, network effects, IDs or dynamic content.
fn passive(
    plan: &Plan,
    inputs: &Inputs,
    sheet: &Sheet,
    arm: ArmsId,
    parent: Option<NodesId>,
    mut roots: Option<&mut Vec<u32>>,
) -> bool {
    if parent.is_none()
        && (plan.slots.iter().any(|row| row.owner == Some(arm))
            || plan.derives.iter().any(|row| row.owner == Some(arm)))
    {
        return false;
    }
    for (site, node) in plan.nodes_at(parent, Some(arm)) {
        let safe = node.handlers.is_empty()
            && node.surface.is_none()
            && matches!(
                NodeType::from_wire(node.node_type),
                Some(NodeType::View | NodeType::Text)
            )
            && node.bindings.iter().all(|id| {
                let binding = plan.binding(id);
                (binding.kind != BindingKind::Prop || binding.id != PropId::Id as u16)
                    && (sheet.binding(id.0) || vm::is_literal(plan, plan.code(binding.expr)))
            });
        let site = NodesId(site as u32);
        if !safe || !passive(plan, inputs, sheet, arm, Some(site), None) {
            return false;
        }
        if let Some(roots) = roots.as_deref_mut() {
            roots.push(site.0);
        }
    }
    for (rid, region) in plan.regions_at(parent, Some(arm)) {
        let constant = vm::is_literal(plan, plan.code(region.subject));
        if region.kind != RegionKind::When || !(constant || inputs.read(region.subject).is_some()) {
            return false;
        }
        for &child in plan.region_arms(exact_plan::RegionsId(rid as u32)) {
            if !passive(plan, inputs, sheet, child, None, roots.as_deref_mut()) {
                return false;
            }
        }
    }
    true
}

// Keep the arm scopes and node indices. Each former else arm moves to a
// second always-present region immediately after its sibling.
fn mount_visible_arms(
    plan: &exact_plan::Plan,
    overlay: &mut crate::plan::WebOverlay,
    visibility: Vec<(usize, Option<ArmsId>)>,
) {
    let view = exact_plan::PlanView::new(plan);
    let yes = literal(plan, overlay, &Value::Bool(true));
    overlay.scale_orders = true;
    for (id, otherwise) in visibility {
        overlay.region_subject_overrides.insert(id as u32, yes);
        let Some(otherwise) = otherwise else { continue };
        let rid = exact_plan::RegionsId(id as u32);
        let mut region = plan.regions[id].clone();
        region.subject = yes;
        let place = exact_plan::SitePlacement {
            parent: view.region_parent(rid),
            arm: view.region_arm(rid),
            order: view.region_order(rid) * 2 + 1,
        };
        let arm_start = (plan.arms.len() + overlay.extra_arms.len()) as u32;
        let new_arms = vec![ArmsId(arm_start), ArmsId(arm_start + 1)];
        overlay.moved_arms.insert(otherwise, ArmsId(arm_start));
        let owner =
            exact_plan::RegionsId((plan.regions.len() + overlay.extra_regions.len()) as u32);
        overlay.extra_regions.push((region, place, new_arms));
        overlay.extra_arms.extend([
            exact_plan::ArmsRow { region: owner },
            exact_plan::ArmsRow { region: owner },
        ]);
    }
}

// Keep private comparisons at their original indices and release their
// platform dependency once their last executable reader was lowered to CSS.
fn bake_unused_derives(
    plan: &exact_plan::Plan,
    overlay: &mut crate::plan::WebOverlay,
    baked: Vec<Option<Value>>,
) {
    if baked.iter().all(Option::is_none) {
        return;
    }
    fn references(plan: &exact_plan::Plan, code: Code) -> impl Iterator<Item = usize> + '_ {
        vm::instructions(plan.code(code))
            .flatten()
            .filter(|i| i.op == Op::LoadDerive)
            .map(|i| i.args[0] as usize)
    }
    let mut uses = vec![0; baked.len()];
    plan.each_code_site(&mut |site| {
        if (site.table == "bindings" && overlay.binding_overrides.contains_key(&site.row))
            || (site.table == "regions"
                && site.field == "subject"
                && overlay.region_subject_overrides.contains_key(&site.row))
        {
            return;
        }
        for id in references(plan, site.code) {
            uses[id] += 1;
        }
    });
    for (id, value) in baked.into_iter().enumerate().rev() {
        if let Some(value) = value.filter(|_| uses[id] == 0) {
            for called in references(plan, plan.derives[id].body) {
                uses[called] -= 1;
            }
            let code = literal(plan, overlay, &value);
            overlay.derive_body_overrides.insert(id as u32, code);
        }
    }
}

pub(crate) struct Subscriber {
    pub install: String,
    pub resize: bool,
}

pub(crate) fn subscriber(plan: &Plan) -> Option<Subscriber> {
    use exact_runner::viewport_reads::{Constant, Reads};

    if !declared(plan) {
        return None;
    }
    let reads = Reads::of(plan);
    if !reads.reads("pointer") {
        return None;
    }
    let compared = reads.media_for("pointer");
    let keywords = POINTERS.map(Pointer::keyword);
    let used = keywords
        .iter()
        .copied()
        .filter(|keyword| {
            compared.as_ref().is_none_or(|values| {
                values.iter().any(
                    |media| matches!(&media.constant, Constant::Str(value) if value == keyword),
                )
            })
        })
        .collect::<Vec<_>>();
    let fallback = keywords
        .iter()
        .find(|keyword| !used.contains(keyword))
        .unwrap_or(&"fine");
    let queries = used
        .iter()
        .map(|value| format!("['{value}',matchMedia('(pointer: {value})')]"))
        .collect::<Vec<_>>()
        .join(",");
    Some(Subscriber {
        install: format!("const platformPointer=[{queries}];function platformPointerValue(){{return platformPointer.find(([,list])=>list.matches)?.[0]??'{fallback}'}}for(const [,list]of platformPointer)list.addEventListener('change',platformChanged);"),
        resize: reads.reads("width") || reads.reads("height"),
    })
}
