//! Put each distinct wire literal from the app corpus on a box in a known parent.
//! A literal's field ordinal, written bit and typed operand survive the reduction.
use super::*;
use exact_plan::{asm::Asm, bytes::Reader, BindingKind, Opcode};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Literal {
    Boolean(bool),
    Number(u64),
    Text(String),
}

impl Literal {
    pub(super) fn read(p: &Plan, b: &exact_plan::BindingsRow) -> Option<Self> {
        let mut r = Reader::new(p.code(b.expr));
        let (op, args) = exact_core_eval::instruction(&mut r).ok()?;
        if exact_core_eval::instruction(&mut r).ok()?.0 != Opcode::Return || !r.is_empty() {
            return None;
        }
        Some(match op {
            Opcode::Bool => Self::Boolean(args[0] != 0),
            Opcode::Number => Self::Number(args[0]),
            Opcode::Str => Self::Text(p.str(exact_plan::StrId(args[0] as u32)).into()),
            _ => return None,
        })
    }

    pub(super) fn install(&self, plan: &mut Plan, id: u16, written: bool) {
        let expr = self.code(plan);
        let b = plan
            .bindings
            .to_mut()
            .iter_mut()
            .find(|b| b.kind == BindingKind::Style && b.id == StyleId::Opacity as u16)
            .unwrap();
        b.id = id;
        b.written = written;
        b.expr = expr;
    }

    fn code(&self, plan: &mut Plan) -> exact_plan::Code {
        let mut expr = Asm::new();
        match self {
            Self::Boolean(b) => expr.bool(*b),
            Self::Number(bits) => expr.number(f64::from_bits(*bits)),
            Self::Text(s) => {
                let id = exact_plan::StrId(plan.strings.len() as u32);
                plan.strings.push(s);
                expr.str(id)
            }
        };
        let bytes = expr.finish();
        let offset = plan.code.len() as u32;
        plan.code.to_mut().extend_from_slice(&bytes);
        exact_plan::Code {
            offset,
            len: bytes.len() as u32,
        }
    }
}

/// A positive observation requires a published scene that changes when only the
/// paired declarations of this field change. The normal comparison uses the original plan.
pub(super) fn scene(p: &Plan) -> Option<scene::Scene> {
    let mut host = reference_host(p).ok()?;
    host.engine.open("/").ok()?;
    (host.receive().ok()? == Some(Verdict::Accepted))
        .then(|| scene::Scene::read(&host.scene, &mut host.identities))
}

pub(super) fn witnessed(
    p: &Plan,
    original: Option<&scene::Scene>,
    bindings: &[exact_plan::BindingsId],
    alternatives: &[Literal],
) -> bool {
    let Some(original) = original else {
        return false;
    };
    alternatives.iter().any(|form| {
        let mut changed = p.clone();
        let expr = form.code(&mut changed);
        for &id in bindings {
            changed.bindings.to_mut()[id.0 as usize].expr = expr;
        }
        scene(&changed).is_some_and(|s| s != *original)
    })
}

pub(super) type HostCounts = [usize; 5];
#[derive(Default)]
pub(super) struct Probe {
    pub host: HostCounts,
    pub typed: [usize; 3],
    pub differences: Vec<String>,
}

pub(super) fn compare(
    forms: BTreeSet<(u16, bool, Literal)>,
    alternatives: &BTreeMap<u16, Vec<Literal>>,
) -> BTreeMap<&'static str, Probe> {
    let probe = contract::compile("component App\n  view\n    column width=200 align-items=\"start\" color=\"#456789\"\n      view opacity=0.5 testId=\"sample\"\n        view width=28 height=10\n        text \"probe\"\n      view width=10 height=8\n").unwrap();
    let marker = probe
        .bindings
        .iter()
        .position(|b| b.kind == BindingKind::Style && b.id == StyleId::Opacity as u16)
        .unwrap();
    let mut fields = BTreeMap::<_, Probe>::new();
    for (id, written, form) in forms {
        let mut plan = probe.clone();
        form.install(&mut plan, id, written);
        let field = StyleId::from_bit(u32::from(id)).unwrap();
        let typed = match app_style_rows::sample(&plan, &plan, field) {
            Some(true) => 0,
            Some(false) => 1,
            None => 2,
        };
        let outcome = generated::compiled(plan.clone(), 0, &[]);
        let class = super::class(&outcome);
        let counts = fields.entry(field.name()).or_default();
        let visible = class != 3
            && typed != 2
            && witnessed(
                &plan,
                scene(&plan).as_ref(),
                &[exact_plan::BindingsId(marker as u32)],
                &alternatives[&id],
            );
        counts.host[if class == 3 || visible { class } else { 4 }] += 1;
        counts.typed[typed] += 1;
        if let generated::Outcome::Ran(run) = outcome {
            if let Some(detail) = run.other.or(run.summed) {
                let detail = detail.replace('\t', " ");
                let value = match form {
                    Literal::Text(s) => format!("{s:?}"),
                    Literal::Number(n) => f64::from_bits(n).to_string(),
                    Literal::Boolean(b) => b.to_string(),
                };
                let cause = if field == StyleId::FontSize {
                    let (mut core, mut interim) = hosts(&plan, false).unwrap();
                    let mut run = Run::default();
                    open(&mut run, &mut core, &mut interim);
                    let text_frame = |s: &Snapshot| {
                        let item = s
                            .tables()
                            .items
                            .into_iter()
                            .find(|n| n.node.kind != 0)
                            .unwrap()
                            .node;
                        (item.width, item.height)
                    };
                    format!(
                        "; core measures one text line and interim two; probe width/height core {:?}, interim {:?}",
                        text_frame(&core.scene),
                        text_frame(&interim.scene)
                    )
                } else {
                    String::new()
                };
                counts
                    .differences
                    .push(format!("{value} (written {written}) {detail}{cause}"));
            }
        }
    }
    fields
}
