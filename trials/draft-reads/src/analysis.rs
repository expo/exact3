//! Which reads in an action could see an earlier write of the same action.
//!
//! The walk is over one action of the compiler's expanded root
//! (`contract_syntax::expand_all`): calls are already expanded in place as
//! `Stmt::Call`, a child's derive is substituted where it is read, and a
//! child's state is a lifted `name#N` slot. Statements run in order; there
//! are no loops among statements, so control flow is the branches of `if`
//! and `match` and the frames of expanded calls. A loop exists only inside an
//! expression (`map`, `filter`, `sortBy` callbacks), which reads and never
//! writes.
//!
//! A write *may* reach a read when some path from the write leads to the
//! read; it *surely* reaches it when the slot is written on every path to
//! the read. Both are reported; the surely set is a subset.

use contract_syntax::{BinOp, Expr, Span, Stmt, TemplatePart, UnOp};
use std::collections::{BTreeMap, BTreeSet};

/// What the walk needs to know about the program around an action.
pub struct Program {
    /// State and mutation slots of the expanded root.
    pub slots: BTreeSet<String>,
    /// Each root derive, with every slot it reads, through other derives too.
    pub derives: BTreeMap<String, BTreeSet<String>>,
    /// Source extents of every authored action body: (source, first, last line).
    pub actions: Vec<(u32, u32, u32)>,
    /// Source extents of every authored derive: (source, first, last line, name).
    pub derive_lines: Vec<(u32, u32, u32, String)>,
    /// A deliberate fault, which the fixtures must refuse (`tests/fixtures.rs`).
    pub seed: Seed,
}

/// The walk's seeded faults, one per behaviour it claims.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Seed {
    #[default]
    None,
    /// A derive's dependence on a slot is not followed.
    NoDerives,
    /// After a branch, a slot either arm wrote counts as written on every path.
    JoinUnion,
    /// An expanded call shares its caller's frame.
    OneFrame,
    /// An assignment's write is recorded before its right side is read.
    WriteFirst,
    /// No path test excludes a write.
    NoExclusion,
}

/// How a flagged read reaches the written slot.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Via {
    /// The slot itself, written in the action's text.
    Direct,
    /// A root derive that depends on the slot.
    Derive(String),
    /// A child's derive, substituted where the child's action reads it.
    ChildDerive(String),
    /// An expression substituted from elsewhere (a prop's or a provider's
    /// argument) that reads the slot.
    Substituted,
}

/// Where the read's value goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// The right side of `target = …`.
    Assign(String),
    /// An argument of a command or a `send`.
    Effect(String),
    /// The value of `let name = …`.
    Let(String),
    /// The condition of an `if` or the subject of a `match` statement.
    Condition,
}

/// One read that could see an earlier write of its action.
#[derive(Clone, Debug)]
pub struct Flag {
    /// The slot, its `#N` lifting removed.
    pub slot: String,
    pub via: Via,
    pub place: Place,
    /// Inside a ternary's or an expression `match`'s test, or in a statement condition.
    pub in_condition: bool,
    /// Inside a `map`/`filter`/`sortBy` callback.
    pub in_callback: bool,
    /// The slot is written on every path to the read.
    pub sure: bool,
    /// The write and the read are in different frames (one is inside an
    /// expanded call).
    pub across_call: bool,
    /// Every reaching write copies the record and leaves the read field as it was.
    pub field_unchanged: bool,
    /// Every reaching write runs only where a test excludes the read's path.
    pub exclusive: bool,
    /// The read's value goes nowhere: an unread `let`, or a write that is
    /// overwritten on every path before anything reads it.
    pub dead: bool,
    pub read: Span,
    pub write: Span,
}

impl Flag {
    /// Whether the observable result could differ under the draft rule.
    pub fn could_differ(&self) -> bool {
        !(self.field_unchanged || self.exclusive || self.dead)
    }
}

/// Everything the walk found in one action.
#[derive(Default, Debug)]
pub struct Found {
    pub flags: Vec<Flag>,
    /// `x = … x …` where nothing wrote `x` before: the right side reads the
    /// snapshot under either rule.
    pub self_updates: Vec<Span>,
    /// A slot written twice on one path: (slot, first, second, surely).
    pub double_writes: Vec<(String, Span, Span, bool)>,
    /// A prop or capture parameter read after a call wrote a slot: the
    /// argument it was bound to is not visible in the expansion.
    pub capture_after_call: Vec<Span>,
    /// Assignments walked, a call's included.
    pub writes: usize,
}

#[derive(Clone)]
struct Write {
    span: Span,
    frame: u32,
    block: Vec<u32>,
    tests: Vec<Test>,
    fields: Option<BTreeSet<String>>,
    read_since: bool,
    killed: bool,
}

/// A test of the path a write or read runs on: `expr` equal to one of some
/// literals (`k == "a" or k == "b"`), or a condition held or refused.
#[derive(Clone, PartialEq)]
enum Test {
    Equals(String, BTreeSet<String>),
    Holds(String, bool),
}

#[derive(Clone, Default)]
struct State {
    /// Every write that may reach here, by slot.
    written: BTreeMap<String, Vec<usize>>,
    /// Slots written on every path to here.
    sure: BTreeSet<String>,
}

struct Walk<'p> {
    p: &'p Program,
    writes: Vec<Write>,
    found: Found,
    frame: u32,
    frames: u32,
    block: Vec<u32>,
    blocks: u32,
    tests: Vec<Test>,
    bound: Vec<String>,
    /// Pending flags whose reach is decided after the walk: (flag index,
    /// write index for an assignment's right side).
    lets_read: BTreeSet<String>,
    pending: Vec<(usize, Option<usize>)>,
}

/// Walk one expanded action.
pub fn action(p: &Program, params: &[String], body: &[Stmt]) -> Found {
    let mut w = Walk {
        p,
        writes: Vec::new(),
        found: Found::default(),
        frame: 0,
        frames: 0,
        block: vec![0],
        blocks: 0,
        tests: Vec::new(),
        bound: params.to_vec(),
        lets_read: BTreeSet::new(),
        pending: Vec::new(),
    };
    let mut st = State::default();
    w.stmts(body, &mut st);
    for (fi, write) in std::mem::take(&mut w.pending) {
        let flag = &mut w.found.flags[fi];
        flag.dead = match (&flag.place, write) {
            (Place::Let(name), _) => !w.lets_read.contains(name),
            (Place::Assign(_), Some(wi)) => w.writes.get(wi).is_some_and(|x| x.killed),
            _ => false,
        };
    }
    w.found
}

/// The slot's name as authored: `count#3` is `count`.
pub fn base(name: &str) -> &str {
    name.split('#').next().unwrap_or(name)
}

impl<'p> Walk<'p> {
    fn stmts(&mut self, body: &[Stmt], st: &mut State) {
        let depth = self.bound.len();
        for s in body {
            self.stmt(s, st);
        }
        self.bound.truncate(depth);
    }

    fn stmt(&mut self, s: &Stmt, st: &mut State) {
        match s {
            Stmt::Let { name, expr, .. } => {
                self.expr(expr, st, &Place::Let(name.clone()), None, false, false);
                self.bound.push(name.clone());
            }
            Stmt::Assign { target, expr, span } => {
                let earlier: Vec<usize> = st.written.get(target).cloned().unwrap_or_default();
                if earlier.is_empty() && reads_name(expr, target) {
                    self.found.self_updates.push(*span);
                }
                if self.p.seed != Seed::WriteFirst {
                    self.expr(
                        expr,
                        st,
                        &Place::Assign(target.clone()),
                        Some(target),
                        false,
                        false,
                    );
                }
                for &e in &earlier {
                    let surely = st.sure.contains(target);
                    self.found.double_writes.push((
                        base(target).to_string(),
                        self.writes[e].span,
                        *span,
                        surely,
                    ));
                    // Overwritten on every path through it, unread since: dead.
                    let w = &self.writes[e];
                    if !w.read_since && w.block.starts_with(&self.block) {
                        self.writes[e].killed = true;
                    }
                }
                self.found.writes += 1;
                self.writes.push(Write {
                    span: *span,
                    frame: self.frame,
                    block: self.block.clone(),
                    tests: self.tests.clone(),
                    fields: copied_fields(target, expr),
                    read_since: false,
                    killed: false,
                });
                st.written
                    .insert(target.clone(), vec![self.writes.len() - 1]);
                st.sure.insert(target.clone());
                if self.p.seed == Seed::WriteFirst {
                    self.expr(
                        expr,
                        st,
                        &Place::Assign(target.clone()),
                        Some(target),
                        false,
                        false,
                    );
                }
            }
            Stmt::Command { name, args, .. } => {
                for a in args {
                    self.expr(a, st, &Place::Effect(name.clone()), None, false, false);
                }
            }
            Stmt::Send { target, args, .. } => {
                for a in args {
                    self.expr(
                        a,
                        st,
                        &Place::Effect(format!("send {target}")),
                        None,
                        false,
                        false,
                    );
                }
            }
            Stmt::Refresh { .. } => {}
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                self.expr(cond, st, &Place::Condition, None, true, false);
                let test = test_of(cond);
                let (mut a, mut b) = (st.clone(), st.clone());
                self.arm(then, &mut a, test.clone().map(|t| (t, true)));
                self.arm(otherwise, &mut b, test.map(|t| (t, false)));
                *st = join(a, b, self.p.seed);
            }
            Stmt::Match {
                subject,
                some,
                none,
                ..
            } => {
                self.expr(subject, st, &Place::Condition, None, true, false);
                let (mut a, mut b) = (st.clone(), st.clone());
                self.bound.push(some.0.clone());
                self.arm(&some.1, &mut a, None);
                self.bound.pop();
                self.arm(none, &mut b, None);
                *st = join(a, b, self.p.seed);
            }
            Stmt::Call { body, .. } => {
                let outer = self.frame;
                self.frames += 1;
                if self.p.seed != Seed::OneFrame {
                    self.frame = self.frames;
                }
                self.stmts(body, st);
                self.frame = outer;
            }
        }
    }

    fn arm(&mut self, body: &[Stmt], st: &mut State, test: Option<(Test, bool)>) {
        self.blocks += 1;
        self.block.push(self.blocks);
        let pushed = match test {
            Some((Test::Holds(e, _), held)) => Some(Test::Holds(e, held)),
            Some((t @ Test::Equals(..), true)) => Some(t),
            Some((Test::Equals(e, l), false)) => Some(Test::Holds(format!("{e} in {l:?}"), false)),
            None => None,
        };
        let n = self.tests.len();
        self.tests.extend(pushed);
        self.stmts(body, st);
        self.tests.truncate(n);
        self.block.pop();
    }

    fn expr(
        &mut self,
        e: &Expr,
        st: &State,
        place: &Place,
        assigning: Option<&String>,
        cond: bool,
        callback: bool,
    ) {
        let go = |w: &mut Self, x: &Expr, c: bool, cb: bool| w.expr(x, st, place, assigning, c, cb);
        match e {
            Expr::Ident(name, span) => {
                self.read(name, None, *span, st, place, assigning, cond, callback)
            }
            Expr::Member(inner, field, _) => match &**inner {
                Expr::Ident(name, span) => self.read(
                    name,
                    Some(field),
                    *span,
                    st,
                    place,
                    assigning,
                    cond,
                    callback,
                ),
                other => go(self, other, cond, callback),
            },
            Expr::Number(..) | Expr::Str(..) | Expr::Bool(..) | Expr::None(_) => {}
            Expr::Template(parts, _) => {
                for p in parts {
                    if let TemplatePart::Expr(x) = p {
                        go(self, x, cond, callback);
                    }
                }
            }
            Expr::List(items, _)
            | Expr::Call(_, items, _)
            | Expr::EnumVariant { args: items, .. } => {
                for x in items {
                    go(self, x, cond, callback);
                }
            }
            Expr::Some(x, _)
            | Expr::NamedArg(_, x, _)
            | Expr::Unary(_, x, _)
            | Expr::ParseId { expr: x, .. }
            | Expr::Typed(x, _, _) => go(self, x, cond, callback),
            Expr::Binary(_, a, b, _) => {
                go(self, a, cond, callback);
                go(self, b, cond, callback);
            }
            Expr::Ternary(c, a, b, _) => {
                go(self, c, true, callback);
                go(self, a, cond, callback);
                go(self, b, cond, callback);
            }
            Expr::Match {
                subject,
                var,
                some,
                none,
                ..
            } => {
                go(self, subject, true, callback);
                self.bound.push(var.clone());
                go(self, some, cond, callback);
                self.bound.pop();
                go(self, none, cond, callback);
            }
            Expr::EnumMatch { subject, arms, .. } => {
                go(self, subject, true, callback);
                for arm in arms {
                    let n = self.bound.len();
                    self.bound.extend(arm.bindings.iter().cloned());
                    go(self, &arm.body, cond, callback);
                    self.bound.truncate(n);
                }
            }
            Expr::Arrow { params, body, .. } => {
                let n = self.bound.len();
                self.bound.extend(params.iter().cloned());
                go(self, body, cond, true);
                self.bound.truncate(n);
            }
            Expr::Let {
                name, value, body, ..
            } => {
                go(self, value, cond, callback);
                self.bound.push(name.clone());
                go(self, body, cond, callback);
                self.bound.pop();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn read(
        &mut self,
        name: &str,
        field: Option<&String>,
        span: Span,
        st: &State,
        place: &Place,
        assigning: Option<&String>,
        cond: bool,
        callback: bool,
    ) {
        if self.bound.iter().any(|b| b == name) {
            if name.starts_with("@capture:") && self.writes.iter().any(|w| w.frame != self.frame) {
                self.found.capture_after_call.push(span);
            }
            self.lets_read.insert(name.to_string());
            return;
        }
        // The slots this read reaches, and how.
        let mut reached: Vec<(String, Via)> = Vec::new();
        if self.p.slots.contains(name) {
            let via = match self.substituted(span) {
                None => Via::Direct,
                Some(Some(d)) => Via::ChildDerive(d),
                Some(None) => Via::Substituted,
            };
            reached.push((name.to_string(), via));
        } else if let Some(deps) = self
            .p
            .derives
            .get(name)
            .filter(|_| self.p.seed != Seed::NoDerives)
        {
            for d in deps {
                reached.push((d.clone(), Via::Derive(name.to_string())));
            }
        }
        for (slot, via) in reached {
            let Some(ws) = st.written.get(&slot) else {
                continue;
            };
            if ws.is_empty() {
                continue;
            }
            for &wi in ws {
                self.writes[wi].read_since = true;
            }
            let ws: Vec<&Write> = ws.iter().map(|&i| &self.writes[i]).collect();
            let field_unchanged = via == Via::Direct
                && field.is_some_and(|f| {
                    ws.iter()
                        .all(|w| w.fields.as_ref().is_some_and(|s| !s.contains(f)))
                });
            let exclusive = self.p.seed != Seed::NoExclusion
                && ws
                    .iter()
                    .all(|w| excludes(&w.tests, &self.tests, &st.written));
            let across_call = ws.iter().any(|w| w.frame != self.frame);
            let write = ws.last().map(|w| w.span).unwrap_or_default();
            let flag = Flag {
                slot: base(&slot).to_string(),
                via,
                place: place.clone(),
                in_condition: cond,
                in_callback: callback,
                sure: st.sure.contains(&slot),
                across_call,
                field_unchanged,
                exclusive,
                dead: false,
                read: span,
                write,
            };
            let assign_write = match (place, assigning) {
                (Place::Assign(_), Some(_)) => Some(self.writes.len()),
                _ => None,
            };
            self.found.flags.push(flag);
            self.pending
                .push((self.found.flags.len() - 1, assign_write));
        }
    }

    /// `None` when the read is written in an action's own text; otherwise
    /// the derive it was substituted from, if any.
    fn substituted(&self, s: Span) -> Option<Option<String>> {
        let inside =
            |&(src, a, b): &(u32, u32, u32)| src == s.source_id && a <= s.line && s.line <= b;
        if self.p.actions.iter().any(inside) {
            return None;
        }
        Some(
            self.p
                .derive_lines
                .iter()
                .find(|(src, a, b, _)| inside(&(*src, *a, *b)))
                .map(|d| d.3.clone()),
        )
    }
}

/// A write whose path test excludes the read's: `e == a` against `e == b`
/// with different literals, or one condition held against refused, where
/// nothing the action wrote is read by `e`.
fn excludes(write: &[Test], read: &[Test], written: &BTreeMap<String, Vec<usize>>) -> bool {
    let stable = |e: &str| !written.keys().any(|k| mentions(e, k));
    write.iter().any(|w| {
        read.iter().any(|r| match (w, r) {
            (Test::Equals(e1, l1), Test::Equals(e2, l2)) => {
                e1 == e2 && l1.is_disjoint(l2) && stable(e1)
            }
            (Test::Holds(e1, h1), Test::Holds(e2, h2)) => e1 == e2 && h1 != h2 && stable(e1),
            (Test::Equals(e1, l1), Test::Holds(e2, false))
            | (Test::Holds(e2, false), Test::Equals(e1, l1)) => {
                *e2 == format!("{e1} in {l1:?}") && stable(e1)
            }
            _ => false,
        })
    })
}

fn mentions(text: &str, name: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || c == '#' || c == '_' || c == '@' || c == ':'))
        .any(|w| w == name)
}

fn test_of(cond: &Expr) -> Option<Test> {
    match cond {
        Expr::Binary(BinOp::Eq, a, b, _) if literal(b) => {
            Some(Test::Equals(shape(a), [shape(b)].into()))
        }
        Expr::Binary(BinOp::Or, a, b, _) => match (test_of(a)?, test_of(b)?) {
            (Test::Equals(e1, mut l1), Test::Equals(e2, l2)) if e1 == e2 => {
                l1.extend(l2);
                Some(Test::Equals(e1, l1))
            }
            _ => Some(Test::Holds(shape(cond), true)),
        },
        Expr::Unary(UnOp::Not, x, _) => match test_of(x)? {
            Test::Holds(e, h) => Some(Test::Holds(e, !h)),
            Test::Equals(e, l) => Some(Test::Holds(format!("{e} in {l:?}"), false)),
        },
        other => Some(Test::Holds(shape(other), true)),
    }
}

fn literal(e: &Expr) -> bool {
    matches!(
        e,
        Expr::Number(..) | Expr::Str(..) | Expr::Bool(..) | Expr::None(_)
    )
}

fn join(a: State, b: State, seed: Seed) -> State {
    let mut written = a.written;
    for (k, v) in b.written {
        let have = written.entry(k).or_default();
        for i in v {
            if !have.contains(&i) {
                have.push(i);
            }
        }
    }
    State {
        written,
        sure: match seed {
            Seed::JoinUnion => a.sure.union(&b.sure).cloned().collect(),
            _ => a.sure.intersection(&b.sure).cloned().collect(),
        },
    }
}

/// `s = Shape(s, f=…)`: the fields the copy replaces.
fn copied_fields(target: &str, e: &Expr) -> Option<BTreeSet<String>> {
    let Expr::Call(_, args, _) = e else {
        return None;
    };
    let (first, rest) = args.split_first()?;
    if !matches!(first, Expr::Ident(n, _) if n == target) {
        return None;
    }
    rest.iter()
        .map(|a| match a {
            Expr::NamedArg(f, _, _) => Some(f.clone()),
            _ => None,
        })
        .collect()
}

/// Whether `e` reads `name` as a free name.
pub fn reads_name(e: &Expr, name: &str) -> bool {
    let mut found = false;
    visit(e, &mut |x| {
        if let Expr::Ident(n, _) = x {
            found |= n == name;
        }
    });
    found
}

/// Every sub-expression of `e`, in order.
pub fn visit(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match e {
        Expr::Template(parts, _) => {
            for p in parts {
                if let TemplatePart::Expr(x) = p {
                    visit(x, f);
                }
            }
        }
        Expr::List(xs, _) | Expr::Call(_, xs, _) | Expr::EnumVariant { args: xs, .. } => {
            xs.iter().for_each(|x| visit(x, f));
        }
        Expr::Some(x, _)
        | Expr::Member(x, _, _)
        | Expr::NamedArg(_, x, _)
        | Expr::Unary(_, x, _)
        | Expr::ParseId { expr: x, .. }
        | Expr::Typed(x, _, _)
        | Expr::Arrow { body: x, .. } => visit(x, f),
        Expr::Binary(_, a, b, _) => {
            visit(a, f);
            visit(b, f);
        }
        Expr::Ternary(a, b, c, _) => [a, b, c].iter().for_each(|x| visit(x, f)),
        Expr::Match {
            subject,
            some,
            none,
            ..
        } => [subject, some, none].iter().for_each(|x| visit(x, f)),
        Expr::EnumMatch { subject, arms, .. } => {
            visit(subject, f);
            arms.iter().for_each(|arm| visit(&arm.body, f));
        }
        Expr::Let { value, body, .. } => {
            visit(value, f);
            visit(body, f);
        }
        _ => {}
    }
}

/// `e` as text with no spans, for comparing expressions by shape.
pub fn shape(e: &Expr) -> String {
    match e {
        Expr::Number(n, _) => format!("{n}"),
        Expr::Str(s, _) => format!("{s:?}"),
        Expr::Bool(b, _) => format!("{b}"),
        Expr::None(_) => "none".into(),
        Expr::Ident(n, _) => n.clone(),
        Expr::Member(x, f, _) => format!("{}.{f}", shape(x)),
        Expr::Template(parts, _) => {
            let inner: Vec<String> = parts
                .iter()
                .map(|p| match p {
                    TemplatePart::Text(t) => t.clone(),
                    TemplatePart::Expr(x) => format!("${{{}}}", shape(x)),
                })
                .collect();
            format!("`{}`", inner.join(""))
        }
        Expr::List(xs, _) => format!("[{}]", xs.iter().map(shape).collect::<Vec<_>>().join(", ")),
        Expr::Call(n, xs, _) => format!(
            "{n}({})",
            xs.iter().map(shape).collect::<Vec<_>>().join(", ")
        ),
        Expr::Some(x, _) => format!("some({})", shape(x)),
        Expr::NamedArg(n, x, _) => format!("{n}={}", shape(x)),
        Expr::Unary(op, x, _) => format!("({op:?} {})", shape(x)),
        Expr::Binary(op, a, b, _) => format!("({} {op:?} {})", shape(a), shape(b)),
        Expr::Ternary(a, b, c, _) => format!("({} ? {} : {})", shape(a), shape(b), shape(c)),
        Expr::Match {
            subject,
            var,
            some,
            none,
            ..
        } => {
            format!(
                "match({}, {var} => {}, {})",
                shape(subject),
                shape(some),
                shape(none)
            )
        }
        Expr::ParseId {
            entity,
            carrier,
            expr,
            ..
        } => {
            format!("parseId<{entity}, {carrier}>({})", shape(expr))
        }
        Expr::EnumVariant {
            enum_name,
            variant,
            args,
            ..
        } => {
            format!(
                "{enum_name}.{variant}({})",
                args.iter().map(shape).collect::<Vec<_>>().join(", ")
            )
        }
        Expr::EnumMatch { subject, arms, .. } => {
            let arms = arms
                .iter()
                .map(|arm| {
                    let qualifier = arm
                        .qualifier
                        .as_ref()
                        .map(|name| format!("{name}."))
                        .unwrap_or_default();
                    format!(
                        "{qualifier}{}({}) => {}",
                        arm.variant,
                        arm.bindings.join(", "),
                        shape(&arm.body)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("match({}, {arms})", shape(subject))
        }
        Expr::Arrow { params, body, .. } => format!("({}) => {}", params.join(", "), shape(body)),
        Expr::Let {
            name, value, body, ..
        } => format!("let {name} = {} in {}", shape(value), shape(body)),
        Expr::Typed(x, _, _) => shape(x),
    }
}
