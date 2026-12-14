//! Prove the finite values of a root numeric slot before printing its length.
use crate::{expr::Scope, plan::Plan};
use contract_syntax::{Expr, Span, Stmt, UnOp};
use exact_plan::bytecode::instructions;
use exact_plan::{Code, Opcode, SlotsId, TypeKind, Value};
use serde::Deserialize;
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    rc::Rc,
};

const MAX_STOPS: usize = 16;

#[derive(Clone, Copy)]
enum Refusal {
    Writer,
    Arms,
    Delivery,
    Persisted,
    Instance,
    Initializer,
    Limit,
}

impl Refusal {
    fn message(self) -> String {
        let fix = match self {
            Self::Writer => "assign the result of a pure function with two constant numeric arms",
            Self::Arms => "make both arms of the writer's conditional function constant numbers",
            Self::Delivery => "resource delivery can supply an unbounded length",
            Self::Persisted => "remove persist from the length's state slot",
            Self::Instance => "use a root-owned state slot for the length",
            Self::Initializer => "initialize the length's state slot with a constant number",
            Self::Limit => {
                return format!("value needs finite constant alternatives; use at most {MAX_STOPS} distinct numeric values for the length")
            }
        };
        format!("value needs finite constant alternatives; {fix}")
    }
}

type Proof = Result<Rc<[f64]>, Refusal>;

#[derive(Clone, Default)]
pub(crate) struct Stops(Rc<BTreeMap<SlotsId, Proof>>);

impl Stops {
    pub(crate) fn collect(plan: &Plan, map: &contract::SourceMap, entry: &Path) -> Self {
        let delivered: BTreeSet<_> = plan.mutations.iter().map(|row| row.slot).collect();
        let mut stores: BTreeMap<_, Vec<_>> = plan
            .bindings
            .iter()
            .filter(super::length)
            .filter_map(|binding| match direct_read(plan, binding.expr)? {
                (Opcode::LoadSlot, id) if !super::fixed_slot(plan, id) => Some(SlotsId(id)),
                _ => None,
            })
            .filter(|id| {
                delivered.contains(id) || plan.type_(plan.slot(*id).ty).kind == TypeKind::Number
            })
            .map(|id| (id, Vec::new()))
            .collect();
        if stores.is_empty() {
            return Self::default();
        }
        // For a live slot, inspect every declared writer, including expanded calls.
        for (index, action) in plan.actions.iter().enumerate() {
            if !action
                .writes
                .iter()
                .any(|id| stores.contains_key(&plan.write(id).slot))
            {
                continue;
            }
            for op in instructions(plan.code(action.body)) {
                let op = op.expect("the compiler validated this action");
                if op.op == Opcode::StoreSlot {
                    if let Some(writers) = stores.get_mut(&SlotsId(op.args[0] as u32)) {
                        writers.push(((index as u64) << 32) | op.pc as u64);
                    }
                }
            }
        }
        let mut sources = Sources::new(map, entry);
        Self(Rc::new(
            stores
                .into_iter()
                .map(|(id, stores)| (id, prove(plan, id, &delivered, &stores, &mut sources)))
                .collect(),
        ))
    }

    pub(super) fn for_binding(
        &self,
        plan: &Plan,
        code: Code,
        continuous: bool,
    ) -> Result<Option<Rc<[f64]>>, String> {
        match direct_read(plan, code) {
            Some((Opcode::LoadSlot, id)) => self
                .0
                .get(&SlotsId(id))
                .filter(|proof| {
                    !continuous
                        || !matches!(proof, Err(Refusal::Writer | Refusal::Arms | Refusal::Limit))
                })
                .cloned()
                .transpose()
                .map_err(Refusal::message),
            Some((Opcode::LoadResource, id))
                if plan.type_(plan.resources[id as usize].ty).kind == TypeKind::Number =>
            {
                Err(Refusal::Delivery.message())
            }
            _ => Ok(None),
        }
    }
}

pub(crate) fn binds_numeric_state(plan: &Plan, code: Code) -> bool {
    matches!(direct_read(plan, code), Some((Opcode::LoadSlot, id))
        if plan.type_(plan.slot(SlotsId(id)).ty).kind == TypeKind::Number)
}

pub(crate) fn direct_read(plan: &Plan, code: Code) -> Option<(Opcode, u32)> {
    let mut ops = instructions(plan.code(code));
    let read = ops.next()?.ok()?;
    if ops.next()?.ok()?.op == Opcode::Return && ops.next().is_none() {
        Some((read.op, read.args[0] as u32))
    } else {
        None
    }
}

fn prove(
    plan: &Plan,
    id: SlotsId,
    delivered: &BTreeSet<SlotsId>,
    stores: &[u64],
    sources: &mut Sources<'_>,
) -> Proof {
    let slot = plan.slot(id);
    if delivered.contains(&id) {
        return Err(Refusal::Delivery);
    }
    if slot.owner.is_some() {
        return Err(Refusal::Instance);
    }
    if slot.persist {
        return Err(Refusal::Persisted);
    }
    if stores.is_empty() || [plan.router, plan.locale, plan.format].contains(&Some(id)) {
        return Err(Refusal::Writer);
    }
    let Some(Value::Number(initial)) = super::constants::evaluate(plan, slot.init) else {
        return Err(Refusal::Initializer);
    };
    if !initial.is_finite() {
        return Err(Refusal::Initializer);
    }
    let mut values = vec![initial];
    for &store in stores {
        for value in sources.arms(store)? {
            if values.iter().all(|n| n.to_bits() != value.to_bits()) {
                if values.len() == MAX_STOPS {
                    return Err(Refusal::Limit);
                }
                values.push(value);
            }
        }
    }
    Ok(values.into())
}

pub(super) fn print(
    plan: &Plan,
    code: Code,
    scope: &Scope,
    stops: &[f64],
    map: &mut impl FnMut(&Value) -> Result<String, String>,
) -> Result<String, String> {
    let slot = crate::expr::lower(plan, code, scope)?;
    let (last, rest) = stops.split_last().expect("the initializer is a stop");
    let mut result = map(&Value::Number(*last))?;
    for &n in rest.iter().rev() {
        let css = map(&Value::Number(n))?;
        let condition = if n == 0. {
            format!("Object.is({slot},{n})")
        } else {
            format!("{slot}==={n}")
        };
        result = format!("({condition}?{css}:{result})");
    }
    Ok(result)
}

type Point = (u32, u32);

fn point(span: Span) -> Point {
    (span.line, span.col)
}

#[derive(Deserialize, Ord, PartialOrd, Eq, PartialEq)]
struct Location {
    file: PathBuf,
    line: u32,
    col: u32,
}

#[derive(Deserialize)]
struct Reference {
    #[serde(flatten)]
    site: Location,
    kind: String,
    to: usize,
}

#[derive(Deserialize)]
struct Symbols {
    definitions: Vec<Location>,
    references: Vec<Reference>,
}

#[derive(Default)]
struct File {
    assignments: BTreeMap<Point, Point>,
    functions: BTreeMap<Point, Result<[f64; 2], Refusal>>,
}

impl File {
    fn parse(text: &str) -> Option<Self> {
        let source = contract_syntax::parse(text).ok()?;
        let mut file = Self::default();
        for f in &source.fns {
            let arms = match &f.body {
                Expr::Ternary(_, yes, no, _) => number(yes)
                    .zip(number(no))
                    .map(|(yes, no)| [yes, no])
                    .ok_or(Refusal::Arms),
                _ => Err(Refusal::Writer),
            };
            file.functions
                .insert(point(source.names.name(f.span)), arms);
        }
        for component in source.components.iter().chain(source.members.iter()) {
            for action in &component.actions {
                file.assignments(&action.body);
            }
        }
        Some(file)
    }

    fn assignments(&mut self, body: &[Stmt]) {
        for stmt in body {
            match stmt {
                Stmt::Assign {
                    expr: Expr::Call(_, _, call),
                    span,
                    ..
                } => {
                    self.assignments.insert(point(*span), point(*call));
                }
                Stmt::If {
                    then, otherwise, ..
                } => {
                    self.assignments(then);
                    self.assignments(otherwise);
                }
                Stmt::Match { some, none, .. } => {
                    self.assignments(&some.1);
                    self.assignments(none);
                }
                _ => {}
            }
        }
    }
}

fn number(expr: &Expr) -> Option<f64> {
    let n = match expr {
        Expr::Number(n, _) => *n,
        Expr::Unary(UnOp::Neg, inner, _) => match inner.as_ref() {
            Expr::Number(n, _) => -*n,
            _ => return None,
        },
        _ => return None,
    };
    n.is_finite().then_some(n)
}

struct Sources<'a> {
    map: &'a contract::SourceMap,
    entry: &'a Path,
    text: BTreeMap<&'a Path, &'a str>,
    files: BTreeMap<PathBuf, Option<File>>,
    callees: OnceCell<Option<BTreeMap<Location, usize>>>,
    definitions: Vec<Location>,
}

impl<'a> Sources<'a> {
    fn new(map: &'a contract::SourceMap, entry: &'a Path) -> Self {
        Self {
            map,
            entry,
            text: map.compiled_sources().collect(),
            files: BTreeMap::new(),
            callees: OnceCell::new(),
            definitions: Vec::new(),
        }
    }

    fn file(&mut self, path: &Path) -> Option<&File> {
        self.files
            .entry(path.into())
            .or_insert_with(|| File::parse(self.text.get(path)?))
            .as_ref()
    }

    fn arms(&mut self, store: u64) -> Result<[f64; 2], Refusal> {
        self.call_arms(store).ok_or(Refusal::Writer)?
    }

    fn call_arms(&mut self, store: u64) -> Option<Result<[f64; 2], Refusal>> {
        let (file, (span, _)) = self.map.write(store)?;
        let (line, col) = *self.file(file)?.assignments.get(&point(span))?;
        let site = Location {
            file: file.into(),
            line,
            col,
        };
        // The compiler resolves authored calls before inlining them. Read that
        // edge so imported aliases and argument calls cannot be mistaken for the writer.
        let callees = self.callees.get_or_init(|| {
            let text: Vec<(std::path::PathBuf, String)> = self
                .text
                .iter()
                .map(|(&p, &s)| (p.to_path_buf(), s.to_owned()))
                .collect();
            let mut session = contract::CompileSession::new();
            session.set_contract_overlays(text);
            let symbols = session.symbols_json(self.entry, None).ok()?;
            let Symbols {
                definitions,
                references,
            } = serde_json::from_str(&symbols).ok()?;
            self.definitions = definitions;
            Some(
                references
                    .into_iter()
                    .filter(|r| r.kind == "fn")
                    .map(|r| (r.site, r.to))
                    .collect(),
            )
        });
        let target = &self.definitions[*callees.as_ref()?.get(&site)?];
        let (file, point) = (target.file.clone(), (target.line, target.col));
        self.file(&file)?.functions.get(&point).copied()
    }
}
