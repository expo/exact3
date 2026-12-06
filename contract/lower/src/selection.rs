//! Declaration choices survive value folding only in the development map.
use crate::sites::Origin;
use crate::tags::AttrTarget;
use crate::{expr, LowerError, Lowerer};
use contract_syntax::{Attr, AuthoredAttribute, Expr, File, Span, UnOp};
use contract_types::Scope;
use exact_kernel::StyleId;
use exact_plan::{
    asm::{Arg, Asm},
    builder::PlanBuilder,
    bytes::Reader,
    BindingKind, BindingsRow, Code, Opcode, Plan,
};
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Clone, Debug)]
pub(crate) struct Input {
    pub name: Option<&'static str>,
    pub condition: Expr,
    pub attribute: Option<Span>,
}
#[derive(Clone, Debug)]
pub(crate) struct Choice {
    pub candidates: Vec<Span>,
    pub value: Expr,
    pub inputs: Vec<Input>,
}
// Visit result leaves, keeping guards and lexical bindings intact.
fn leaves(e: &Expr, f: &impl Fn(&Expr) -> Expr) -> Expr {
    match e {
        Expr::Ternary(c, a, b, s) => Expr::Ternary(
            c.clone(),
            Box::new(leaves(a, f)),
            Box::new(leaves(b, f)),
            *s,
        ),
        Expr::Match {
            subject,
            var,
            some,
            none,
            span,
        } => Expr::Match {
            subject: subject.clone(),
            var: var.clone(),
            some: Box::new(leaves(some, f)),
            none: Box::new(leaves(none, f)),
            span: *span,
        },
        Expr::Let {
            name,
            value,
            body,
            authored,
            pat,
            span,
        } => Expr::Let {
            name: name.clone(),
            value: value.clone(),
            body: Box::new(leaves(body, f)),
            authored: *authored,
            pat: pat.clone(),
            span: *span,
        },
        e => f(e),
    }
}
impl Choice {
    pub fn unwritten(span: Span) -> Self {
        Self {
            candidates: vec![],
            value: Expr::None(span),
            inputs: vec![],
        }
    }
    pub fn row(value: &Expr, span: Span) -> Self {
        Self {
            candidates: vec![span],
            value: leaves(value, &|e| match e {
                Expr::None(_) => e.clone(),
                _ => Expr::Number(0.0, span),
            }),
            inputs: vec![],
        }
    }
    pub fn choose(
        condition: Expr,
        mut yes: Self,
        mut no: Self,
        name: Option<&'static str>,
        attribute: Option<Span>,
    ) -> Result<Self, LowerError> {
        let offset = yes.candidates.len() as f64;
        no.value = leaves(&no.value, &|e| match e {
            Expr::Number(n, s) => Expr::Number(n + offset, *s),
            _ => e.clone(),
        });
        yes.candidates.extend(no.candidates);
        let span = condition.span();
        let value = crate::states::choose(condition.clone(), yes.value, no.value, span)?;
        let mut inputs = vec![Input {
            name,
            condition,
            attribute,
        }];
        inputs.extend(yes.inputs);
        inputs.extend(no.inputs);
        Ok(Self {
            candidates: yes.candidates,
            value,
            inputs,
        })
    }
}
#[derive(Debug, Clone)]
pub(crate) struct Pending {
    pub key: u64,
    pub choice: Choice,
    pub scope: Scope,
    pub locals: u16,
    /// The compiled declaration it was lowered in, `None` for the root.
    pub def: Option<exact_plan::ComponentDefsId>,
}
/// Bytecode and source choices belonging only to a development build.
#[derive(Debug, Clone)]
pub struct Selection {
    /// Node and style row packed into one identity.
    pub key: u64,
    /// Every declaration, including equal-valued competitors.
    pub candidates: Vec<Span>,
    /// Evaluated in the mounted node's committed lexical frames.
    pub winner: Code,
    /// Per-candidate admission, checked against a claimed winner at read time.
    pub guards: Vec<Code>,
    /// State name (none for a class condition), condition range and code.
    pub inputs: Vec<(Option<&'static str>, (Span, Span), Code)>,
}
impl<'a> Lowerer<'a> {
    pub(crate) fn selection_program(
        &mut self,
        plan: &Plan,
        file: &'a File,
    ) -> Result<(), LowerError> {
        let Some(sites) = &mut self.sites else {
            return Ok(());
        };
        let pending = std::mem::take(&mut sites.pending);
        if pending.is_empty() {
            return Ok(());
        }
        let authored = Authored::new(file);
        self.b = PlanBuilder::from_plan(plan.clone());
        let mut out = vec![];
        for p in pending {
            let selection = self.in_declaration(p.def, |l| l.selection(p, &authored))?;
            out.push(selection);
        }
        let program = std::mem::take(&mut self.b)
            .finish()
            .map_err(|e| LowerError {
                id: "lower-selection",
                message: e.to_string(),
                span: self.root.span,
            })?;
        let sites = self.sites.as_mut().expect("mapped");
        #[cfg(test)]
        {
            sites.authored_attribute_entries = self
                .authored_choices
                .as_ref()
                .unwrap_or(&authored)
                .indexed_count();
        }
        sites.selections = out;
        sites.selection_program = Some(program);
        Ok(())
    }

    /// Compile one queued choice under the name tables now active.
    fn selection(&mut self, p: Pending, authored: &Authored<'a>) -> Result<Selection, LowerError> {
        let guard_span = self.root.span;
        let compile = |lowerer: &mut Self, value: &Expr| {
            let mut a = Asm::new();
            let mut locals = p.locals;
            expr::compile(lowerer, &mut a, value, &p.scope, &mut locals)?;
            Ok::<_, LowerError>(lowerer.b.code(a))
        };
        let winner = compile(self, &p.choice.value)?;
        let guards = (0..p.choice.candidates.len())
            .map(|i| {
                compile(
                    self,
                    &leaves(&p.choice.value, &|e| {
                        Expr::Bool(matches!(e,Expr::Number(n,_) if *n==i as f64), guard_span)
                    }),
                )
            })
            .collect::<Result<_, LowerError>>()?;
        let inputs = p
            .choice
            .inputs
            .into_iter()
            .map(|input| {
                let sites = self.sites.as_ref().expect("mapped");
                let range = input
                    .attribute
                    .and_then(|span| {
                        self.authored_choices
                            .as_ref()
                            .unwrap_or(authored)
                            .get(span)?
                            .condition_range()
                    })
                    .unwrap_or_else(|| {
                        let span = input.condition.span();
                        (span, sites.extents.get(&span).copied().unwrap_or(span))
                    });
                Ok((input.name, range, compile(self, &input.condition)?))
            })
            .collect::<Result<_, LowerError>>()?;
        Ok(Selection {
            key: p.key,
            candidates: p.choice.candidates,
            winner,
            guards,
            inputs,
        })
    }
}

/// An authored attribute and its two numeric source ranges.
#[derive(Debug, Clone)]
pub struct AttributeArms {
    /// Node and style row packed into one identity.
    pub key: u64,
    /// The name on the node.
    pub attribute: String,
    /// Selects leaf zero or one in the node's committed frame.
    /// Its offset is relative to the arm code suffix.
    pub winner: Code,
    /// First and last source tokens of each number, including its sign.
    pub leaves: [[Span; 2]; 2],
    /// Inclusive start and exclusive end of the condition.
    pub condition: [Span; 2],
}

/// Index own attributes before expansion substitutes component names.
pub(crate) struct Authored<'a> {
    file: &'a File,
    attrs: OnceCell<BTreeMap<Span, AuthoredAttribute<'a>>>,
}

impl<'a> Authored<'a> {
    pub fn new(file: &'a File) -> Self {
        Self {
            file,
            attrs: OnceCell::new(),
        }
    }

    fn get(&self, span: Span) -> Option<&AuthoredAttribute<'a>> {
        self.attrs
            .get_or_init(|| {
                self.file
                    .authored_attributes()
                    .map(|site| (site.attribute().span, site))
                    .collect()
            })
            .get(&span)
    }

    #[cfg(test)]
    fn indexed_count(&self) -> usize {
        self.attrs.get().map_or(0, BTreeMap::len)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        sites: &mut crate::Sites,
        node: exact_plan::NodesId,
        plan: &Plan,
        bindings: &[BindingsRow],
        origins: &[Origin],
        competing: &BTreeSet<u16>,
        looks: &[(u8, Vec<BindingsRow>)],
        class: Option<&Attr>,
        styles: &BTreeMap<String, Vec<Attr>>,
    ) {
        for (binding, origin) in bindings.iter().zip(origins) {
            let Some((mut arms, code)) = self.admit_attribute(
                plan, binding, origin, bindings, origins, competing, looks, class, styles,
            ) else {
                continue;
            };
            arms.key = (u64::from(node.0) << 32) | u64::from(binding.id);
            arms.winner = Code {
                offset: sites.arm_program.len() as u32,
                len: code.len() as u32,
            };
            sites.arm_program.extend(code);
            sites.attribute_arms.push(arms);
        }
    }

    /// Admit a node's own authored attribute when it has no competing binding
    /// from any source. It must lower under its authored name as one logical
    /// row (the two gap axes share one value and one record). Its value must be
    /// a single ternary, optionally parenthesized. The condition must be a bare
    /// Boolean state, component property, derive, or parameter name in scope,
    /// or its negation. Both arms must be signed or unsigned number literals.
    #[allow(clippy::too_many_arguments)]
    fn admit_attribute(
        &self,
        plan: &Plan,
        binding: &BindingsRow,
        origin: &Origin,
        bindings: &[BindingsRow],
        origins: &[Origin],
        competing: &BTreeSet<u16>,
        looks: &[(u8, Vec<BindingsRow>)],
        class: Option<&Attr>,
        styles: &BTreeMap<String, Vec<Attr>>,
    ) -> Option<(AttributeArms, Vec<u8>)> {
        let Origin::Own(Some(written)) = origin else {
            return None;
        };
        if binding.kind != BindingKind::Style {
            return None;
        }
        let site = self.get(written.span)?;
        let attr = site.attribute();
        if !attr.written || attr.name != written.name {
            return None;
        }
        let Expr::Ternary(condition, yes, no, _) = &attr.value else {
            return None;
        };
        match &**condition {
            Expr::Ident(..) => {}
            Expr::Unary(UnOp::Not, inner, _) if matches!(&**inner, Expr::Ident(..)) => {}
            _ => return None,
        }
        let (first, last) = site.condition_range()?;
        let yes = NumberArm::new(yes)?;
        let no = NumberArm::new(no)?;
        let AttrTarget::Styles(rows) = crate::tags::attr_valued(&attr.name, &attr.value)? else {
            return None;
        };
        let row = match rows {
            [row]
                if !matches!(
                    row,
                    StyleId::Transform | StyleId::Scale | StyleId::Animation
                ) && row
                    .name()
                    .bytes()
                    .map(|b| if b == b'_' { b'-' } else { b })
                    .eq(attr.name.bytes()) =>
            {
                *row
            }
            [StyleId::RowGap, StyleId::ColumnGap] if attr.name == "gap" => StyleId::RowGap,
            _ => return None,
        };
        if binding.id != row as u16
            || rows.iter().any(|row| competing.contains(&(*row as u16)))
            || looks
                .iter()
                .flat_map(|(_, rows)| rows)
                .any(|b| b.kind == BindingKind::Style && rows.iter().any(|row| b.id == *row as u16))
        {
            return None;
        }
        // A same-name class binding is removed by class expansion before it
        // reaches the deduplicator. Check the two possible class sources.
        if class.is_some_and(|class| {
            let binds = |value: &Expr| {
                let Expr::Ident(name, _) = value else {
                    return false;
                };
                styles.get(name).is_some_and(|attrs| {
                    attrs.iter().any(|a| {
                        crate::anatomy::rows_of(a)
                            .iter()
                            .any(|row| rows.contains(row))
                    })
                })
            };
            match &class.value {
                Expr::Ternary(_, yes, no, _) => binds(yes) || binds(no),
                value => binds(value),
            }
        }) {
            return None;
        }
        if rows.len() == 2
            && !bindings.iter().zip(origins).any(|(b, origin)| {
                b.kind == BindingKind::Style
                    && b.id == StyleId::ColumnGap as u16
                    && b.expr == binding.expr
                    && matches!(origin, Origin::Own(Some(other)) if other.span == written.span)
            })
        {
            return None;
        }

        // Reuse the load that painting selected. An inlined prop or derive
        // can read an existing at-read row; its body belongs to the plan.
        let mut painted = Reader::new(plan.code(binding.expr));
        let mut asm = Asm::new();
        match Opcode::from_wire(painted.u8().ok()?)? {
            op @ (Opcode::LoadSlot | Opcode::LoadDerive) => {
                asm.op(op, &[Arg::Idx(painted.u32().ok()?)]);
            }
            op @ (Opcode::LoadParam | Opcode::LoadItem | Opcode::LoadBound) => {
                asm.op(op, &[Arg::U16(painted.u16().ok()?)]);
                asm.simple(Opcode::Not).simple(Opcode::Not);
            }
            Opcode::Bool => {
                asm.bool(painted.u8().ok()? != 0)
                    .bool(true)
                    .simple(Opcode::Eq);
            }
            _ => return None,
        }
        let inverted = painted.peek() == Some(Opcode::Not as u8);
        if inverted {
            painted.u8().ok()?;
        }
        let otherwise = jump_target(&mut painted, Opcode::JumpIfFalse)?;
        yes.read(&mut painted)?;
        let end = jump_target(&mut painted, Opcode::Jump)?;
        (otherwise == painted.position()).then_some(())?;
        no.read(&mut painted)?;
        (end == painted.position()
            && painted.u8().ok()? == Opcode::Return as u8
            && painted.is_empty())
        .then_some(())?;

        let otherwise = asm.label();
        let end = asm.label();
        asm.jump_if_false(otherwise)
            .number(if inverted { 1.0 } else { 0.0 })
            .jump(end)
            .place(otherwise)
            .number(if inverted { 0.0 } else { 1.0 })
            .place(end);
        Some((
            AttributeArms {
                key: 0,
                attribute: attr.name.clone(),
                winner: Code::default(),
                leaves: [yes.range, no.range],
                condition: [first, last],
            },
            asm.finish(),
        ))
    }
}

fn jump_target(code: &mut Reader<'_>, expected: Opcode) -> Option<usize> {
    (code.u8().ok()? == expected as u8).then_some(())?;
    Some(code.u32().ok()? as usize)
}

struct NumberArm {
    value: f64,
    negated: bool,
    range: [Span; 2],
}
impl NumberArm {
    fn new(expr: &Expr) -> Option<Self> {
        let (value, negated, range) = match expr {
            Expr::Number(value, number) => (*value, false, [*number, *number]),
            Expr::Unary(UnOp::Neg, value, sign) => match &**value {
                Expr::Number(value, number) => (*value, true, [*sign, *number]),
                _ => return None,
            },
            _ => return None,
        };
        Some(Self {
            value,
            negated,
            range,
        })
    }

    fn read(&self, code: &mut Reader<'_>) -> Option<()> {
        (code.u8().ok()? == Opcode::Number as u8
            && code.f64().ok()?.to_bits() == self.value.to_bits())
        .then_some(())?;
        if self.negated && code.u8().ok()? != Opcode::Neg as u8 {
            return None;
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CaptureSites, Profile};

    fn check_no_index(entries: usize) -> Result<(), usize> {
        if entries != 0 {
            return Err(entries);
        }
        Ok(())
    }

    #[test]
    fn authored_condition_ranges_survive_the_compiler_pipeline() {
        const ROOT: &str = "fn unit(): number = 1\nfn total(): number = unit() + unit()\ncomponent App\n  state flag = true\n  view\n    column gap=(((total() > 0) and flag) ? 1 : 2)\n      Panel(show=flag)\n      Panel(show=flag)\n";
        let root_guard = "((total() > 0) and flag)";
        let mut assertions = 0;
        for guard in ["show", "(show)", "not (show)", "not ((show))"] {
            let panel = format!(
                "component Panel\n  props\n    show: bool\n  view\n    column gap=({guard} ? 1 : 2)\n"
            );
            let mut file = contract_syntax::parse_source(ROOT, 3).unwrap();
            let child = contract_syntax::parse_source(&panel, 9).unwrap();
            file.names.extend(child.names).unwrap();
            file.components.extend(child.components);

            let expanded = contract_syntax::expand_mapped(&file).unwrap();
            let inlined = contract_syntax::inline(&file).unwrap();
            for views in [&expanded.root.view, &inlined] {
                assert_eq!(contract_syntax::Node::walk(views).count(), 3);
            }
            let shared = contract_syntax::share_calls(&file.fns[1].body, &|name| name == "unit");
            assert!(matches!(shared, Expr::Let { .. }));
            let checked = contract_types::check_all(&file, true, crate::tags::style, None).unwrap();
            let analysis = contract_analyze::check_all(&checked).unwrap();
            let (plan, sites) = crate::lower_all(
                &checked,
                &analysis,
                None,
                crate::CaptureSites::Selection,
                crate::Profile::Web,
                None,
            )
            .unwrap();
            assert_eq!(plan.nodes.len(), 2);

            fn check_range(
                (first, last): (Span, Span),
                source: &str,
                source_id: u32,
                line: u32,
                guard: &str,
            ) {
                assert_eq!((first.source_id, last.source_id), (source_id, source_id));
                assert_eq!((first.line, last.line), (line, line));
                let text = source.lines().nth(line as usize - 1).unwrap();
                assert_eq!(
                    &text[first.col as usize - 1..last.end_col as usize - 1],
                    guard
                );
            }

            let index = Authored::new(&file);
            let actual: Vec<_> = file
                .authored_attributes()
                .filter_map(|site| index.get(site.attribute().span).unwrap().condition_range())
                .collect();
            assert_eq!(actual.len(), 2);
            check_range(actual[0], ROOT, 3, 6, root_guard);
            check_range(actual[1], &panel, 9, 5, guard);
            let sites = sites.unwrap();
            assert_eq!(sites.attribute_arms.len(), 1);
            for arm in sites.attribute_arms {
                let [first, last] = arm.condition;
                check_range((first, last), &panel, 9, 5, guard);
            }
            assertions += actual.len();
        }
        assert_eq!(assertions, 8);
    }

    #[test]
    fn state_only_mapped_selection_indexes_no_authored_attributes() {
        for size in [10, 1_000] {
            let mut source = String::from(
                "component App\n  state busy = true\n  view\n    column disabled=busy\n      :disabled\n        opacity=0.5\n",
            );
            for i in 0..size {
                source.push_str(&format!("      column testId=\"unrelated-{i}\"\n"));
            }
            let file = contract_syntax::parse(&source).unwrap();
            let checked = contract_types::check_all(&file, true, crate::tags::style, None).unwrap();
            let analysis = contract_analyze::check_all(&checked).unwrap();
            for capture in [
                CaptureSites::Mapped,
                CaptureSites::WithOmissions,
                CaptureSites::Publication { omissions: false },
                CaptureSites::Publication { omissions: true },
                CaptureSites::Selection,
            ] {
                let start = std::time::Instant::now();
                let (_, sites) =
                    crate::lower_all(&checked, &analysis, None, capture, Profile::Web, None)
                        .unwrap();
                let sites = sites.unwrap();
                assert_eq!(sites.nodes.len(), size + 1);
                assert_eq!(sites.selections.len(), 1);
                assert_eq!(sites.selections[0].inputs.len(), 1);
                assert_eq!(sites.selections[0].inputs[0].0, Some("disabled"));
                eprintln!(
                    "{size} unrelated views, {} authored index entries, {:?}",
                    sites.authored_attribute_entries,
                    start.elapsed()
                );
                assert_eq!(check_no_index(sites.authored_attribute_entries), Ok(()));
                if capture == CaptureSites::Mapped {
                    // Force indexing for a source whose choice needs no attribute.
                    let eager = Authored::new(&file);
                    let first = file.authored_attributes().next().unwrap().attribute().span;
                    assert!(eager.get(first).is_some());
                    let refusal = check_no_index(eager.indexed_count()).unwrap_err();
                    assert_eq!(refusal, size + 2);
                    eprintln!("eager index refused: {refusal} entries");
                }
            }
        }
    }

    #[test]
    fn only_selection_capture_builds_an_attribute_evaluator() {
        let file = contract_syntax::parse(
            "component App\n  state on = true\n  view\n    column gap=(on ? 1 : 2)\n",
        )
        .unwrap();
        let checked = contract_types::check_all(&file, true, crate::tags::style, None).unwrap();
        let analysis = contract_analyze::check_all(&checked).unwrap();
        for (capture, bytes) in [
            (CaptureSites::None, 0),
            (CaptureSites::Mapped, 0),
            (CaptureSites::WithOmissions, 0),
            (CaptureSites::Publication { omissions: false }, 0),
            (CaptureSites::Publication { omissions: true }, 0),
            (CaptureSites::Selection, 34),
        ] {
            let (_, sites) =
                crate::lower_all(&checked, &analysis, None, capture, Profile::Web, None).unwrap();
            assert_eq!(sites.map_or(0, |s| s.arm_program.len()), bytes);
        }
    }
}
