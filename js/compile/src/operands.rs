//! Operands without copies (LLP 1189 §12.4, stage C1).
//!
//! A local that no closure captures lives in one register of its function,
//! and only code of that function can write it. So an operand that is read
//! and consumed before any other code of the function runs can be that
//! register itself, and a value stored into a local can be computed into the
//! local's register by the instruction that makes it.
//!
//! A binding check is left out where the binding is provably initialised: a
//! `let`, `const` or class binding read in the function that declares it, at
//! a point the compiler reaches after the binding's declaration in the same
//! block. A block runs from its first statement, every jump into it lands at
//! its start or at a loop head before the declaration (a fresh iteration
//! makes the binding again, in its dead zone), and leaving it ends the
//! binding's scope, so every use the compiler reaches later in that block
//! runs after the declaration. Three things break that order and are
//! excluded: a closure may run before the declaration (its creation must
//! inherit the proof); a `switch` jumps from its discriminant to any
//! case (a binding declared in a case keeps its check in every other case);
//! and a block compiled more than once, as a `finally` block is at each exit,
//! forgets its declarations when it ends. A generator resumes where it
//! suspended with its registers as they were, and an exception edge leaves
//! the block or enters a handler outside it, so neither reaches a use before
//! the declaration. The profile has no direct `eval` and no mapped
//! `arguments`, so nothing else writes a local.
//!
//! A binding declared in a block outside a `switch`, whose register no
//! closure shares, gets no dead-zone marker at all: a use the compiler reaches
//! before its declaration is in the dead zone whenever it runs, and throws
//! the error the marker's check throws.
use super::*;

/// Nodes the walk that decides whether an expression can write a local visits
/// before it answers "it may".
const WALK: u32 = 64;

/// Development defects for the counted and semantic laws.
#[derive(Clone, Copy, Default)]
pub struct Seeds {
    /// Every operand is copied to a fresh register and every value is moved
    /// into its local.
    pub copy_operands: bool,
    /// Every lexical binding gets its marker and every read its check.
    pub check_bindings: bool,
    /// An update expression reads, converts, steps and stores through four
    /// temporaries.
    pub update_temporaries: bool,
    /// Unsound, for the family that must refuse it: a scope's end and a
    /// `switch` case forget no proof.
    pub keep_proofs: bool,
    /// Unsound, for the family that must refuse it: an operand held while
    /// later operands are evaluated is its local's own register even where
    /// they write it.
    pub hold_always: bool,
    /// Every captured binding lives in a cell its closures share (stage C3).
    pub cells: bool,
    /// Unsound, for the family that must refuse it: every captured binding
    /// is held by value, whatever assigns it and wherever its closures are
    /// made.
    pub values: bool,
    /// Unsound, for the differential that must refuse it: a parameter a
    /// later `var` or function declaration names again is held by value, as
    /// if that declaration wrote nothing.
    pub redeclared_values: bool,
    /// A function is made by `NewClosure` and completed by the `\0function`
    /// helper.
    pub function_helper: bool,
    /// Unsound, for the family that must refuse it: every function is made
    /// as one that constructs.
    pub functions_construct: bool,
    /// Every class field is defined by its own call of the `\0publicField`
    /// helper.
    pub field_helper: bool,
    /// Unsound, for the family that must refuse it: a run of class fields
    /// takes fields whose initialisers are not constants, so they are all
    /// evaluated before the first field is defined.
    pub field_runs_any: bool,
    /// An object literal with a spread calls the `\0copyDataProperties`
    /// helper for each spread and the `\0publicField` helper for each named
    /// property.
    pub literal_helpers: bool,
    /// Unsound, for the family that must refuse it: the instruction for a
    /// leading spread takes the first named literal of a longer run, so
    /// the others are defined one at a time.
    pub spread_splits: bool,
    /// Start a rotated pre-test loop at its body.
    pub skip_entry_test: bool,
    /// Bind an incoming argument in place even across a default initializer.
    pub in_place_defaults: bool,
    /// Treat the value of the loop test as an invariant literal.
    pub hoist_loop_test: bool,
}

impl<'a> Compiler<'a> {
    #[cfg(debug_assertions)]
    pub(super) fn seeded(&self, f: fn(&Seeds) -> bool) -> bool {
        f(&self.seeds)
    }
    #[cfg(not(debug_assertions))]
    pub(super) fn seeded(&self, _: fn(&Seeds) -> bool) -> bool {
        false
    }

    /// An operand its consumer reads before any other code of the function
    /// runs: a local's own register, checked if its initialisation is not
    /// proven, or the value of any other expression.
    pub(super) fn operand(&mut self, x: &'a Expr) -> Result<Reg> {
        if let Some(r) = statement::LoopLiteral::of(x).and_then(|v| self.cached_literal(v)) {
            return Ok(r);
        }
        if let ExprKind::Local(id) = x.kind {
            // A binding check emitted here reports the name's source range.
            let previous = self.position.replace(x.span);
            let direct = self.direct(id);
            self.position = previous;
            if let Some(r) = direct {
                return Ok(r);
            }
        }
        self.expr(x)
    }

    /// An operand held while `later` is evaluated: its own register only if
    /// nothing in `later` can write a local.
    pub(super) fn held(&mut self, x: &'a Expr, later: &[&'a Expr]) -> Result<Reg> {
        if self.seeded(|s| s.hold_always) || later.iter().all(|e| Self::writes_nothing(e)) {
            self.operand(x)
        } else {
            self.expr(x)
        }
    }

    /// The register of a local this function owns and no closure shares.
    pub(super) fn direct(&mut self, id: Id) -> Option<Reg> {
        let symbol = &self.m.symbols[id];
        if self.seeded(|s| s.copy_operands)
            || symbol.global
            || self.in_cell(id)
            || self.frame().lazy_arguments == Some(id)
            || self.frame().lazy_arrays.contains(&id)
        {
            return None;
        }
        let r = *self.frame().locals.get(&id)?;
        self.check(id, r);
        Some(r)
    }

    /// The dead-zone check of a read of `id` whose value is in `r`.
    pub(super) fn check(&mut self, id: Id, r: Reg) {
        if !self.m.symbols[id].lexical || self.proven(id) {
            return;
        }
        // A closure can run only after it has been created. An enclosing
        // declaration already reached at that point initialized this exact
        // global or captured cell. A fresh iteration gets a different cell.
        if self.p.fuel_schedule() >= 12
            && !self.helpers
            && !self.seeded(|s| s.check_bindings)
            && self
                .frames
                .iter()
                .rev()
                .skip(1)
                .any(|frame| frame.proven.contains(&id))
        {
            return;
        }
        // A closure holds by value only a binding whose declaration had run
        // when the closure was made, so its copy is never the marker.
        let symbol = &self.m.symbols[id];
        if symbol.captured
            && !symbol.global
            && !self.in_cell(id)
            && !self.frame().locals.contains_key(&id)
            && !self.seeded(|s| s.check_bindings || s.values)
        {
            return;
        }
        let class = self.error_slot("ReferenceError");
        if self.frame().unmarked.contains(&id) {
            // Reached before its declaration: in its dead zone whenever it runs.
            let empty = self.value(Op::LoadGlobal, &[SYMBOL_REGISTRY]);
            self.emit(Op::CheckBinding, &[empty, SYMBOL_REGISTRY, class]);
        } else {
            self.emit(Op::CheckBinding, &[r, SYMBOL_REGISTRY, class]);
        }
    }

    pub(super) fn proven(&self, id: Id) -> bool {
        !self.seeded(|s| s.check_bindings) && self.frames.last().unwrap().proven.contains(&id)
    }

    /// `id` is initialised wherever the compiler goes from here until the
    /// scope that declares it ends.
    pub(super) fn prove(&mut self, id: Id) {
        let f = self.frame();
        if f.proven.insert(id) {
            f.proven_order.push(id);
        }
    }

    /// The proofs made so far, to forget those made after it.
    pub(super) fn proofs(&mut self) -> usize {
        self.frame().proven_order.len()
    }

    pub(super) fn forget(&mut self, mark: usize) {
        if self.seeded(|s| s.keep_proofs) {
            return;
        }
        let f = self.frame();
        for id in f.proven_order.drain(mark..) {
            f.proven.remove(&id);
        }
    }

    /// Whether a fresh binding of `id` needs its dead-zone marker.
    pub(super) fn marked(&mut self, id: Id) -> bool {
        let f = self.frames.last().unwrap();
        let unmarked =
            !self.seeded(|s| s.check_bindings) && !f.in_switch && f.declared.contains(&id);
        if unmarked {
            self.frame().unmarked.insert(id);
        }
        !unmarked
    }

    /// Writes `value`, which the caller does not read again, into `dst`: the
    /// instruction that made it writes `dst` instead when it is the last one
    /// emitted, nothing jumps past it and `value` is a temporary, else a
    /// `Move` copies it. A local's register is read again wherever the local
    /// is, so the instruction that wrote it keeps its destination.
    pub(super) fn into(&mut self, value: Reg, dst: Reg) {
        if value == dst {
            return;
        }
        let copy = self.seeded(|s| s.copy_operands);
        let f = self.frame();
        if let (Some((at, made)), false) = (f.last, copy || value < f.locals_end) {
            f.last = None;
            let code = &mut f.body.code;
            if made == value && code[at] == exact_js_vm_api::bytecode::WIDE {
                code[at + 2..at + 6].copy_from_slice(&dst.to_le_bytes());
                return;
            }
            if made == value && dst <= 255 {
                code[at + 1] = dst as u8;
                return;
            }
        }
        self.emit(Op::Move, &[dst, value]);
    }

    /// Stores `value`, which the caller does not read again, into the local
    /// `id` after its check.
    pub(super) fn store_local(&mut self, id: Id, value: Reg) -> bool {
        let symbol = &self.m.symbols[id];
        if symbol.global || self.in_cell(id) || symbol.immutable {
            return false;
        }
        let Some(&r) = self.frame().locals.get(&id) else {
            return false;
        };
        if symbol.lexical && !self.proven(id) {
            self.read(id);
        }
        self.into(value, r);
        true
    }

    /// An expression whose value is not used.
    pub(super) fn effect(&mut self, x: &'a Expr) -> Result<()> {
        let previous = self.position.replace(x.span);
        let result = self.effect_here(x);
        self.position = previous;
        result
    }

    fn effect_here(&mut self, x: &'a Expr) -> Result<()> {
        match &x.kind {
            ExprKind::Update(op, target, _) if !self.seeded(|s| s.update_temporaries) => {
                if let ExprKind::Local(id) = target.kind {
                    let step = if op == "++" {
                        Op::Increment
                    } else {
                        Op::Decrement
                    };
                    if !self.m.symbols[id].immutable {
                        if let Some(r) = self.direct(id) {
                            let one = self.number_operand(1.);
                            self.emit(step, &[r, r, one]);
                            return Ok(());
                        }
                    }
                }
                // The value is unused, so the prefix form's single conversion serves.
                self.update(op, target, true)?;
            }
            ExprKind::Assign(op, lhs, rhs) => {
                if let (ExprKind::Local(id), true) = (&lhs.kind, !self.seeded(|s| s.copy_operands))
                {
                    let id = *id;
                    if op == "=" {
                        let value = self.operand(rhs)?;
                        if !self.store_local(id, value) {
                            let place = expression::Place::Binding(id);
                            self.store(&place, value);
                        }
                        return Ok(());
                    }
                    let op = op.trim_end_matches('=');
                    if !matches!(op, "&&" | "||" | "??") && !self.m.symbols[id].immutable {
                        if let Some(old) = self.held_local(id, rhs) {
                            let value = self.operand(rhs)?;
                            let result = self.binary(op, old, value, x.span)?;
                            self.store_local(id, result);
                            return Ok(());
                        }
                    }
                }
                self.expr(x)?;
            }
            ExprKind::Sequence(xs) => {
                for x in xs {
                    self.effect(x)?;
                }
            }
            _ => {
                self.expr(x)?;
            }
        }
        Ok(())
    }

    /// A local's own register as the left operand of `rhs`, if `rhs` cannot write it.
    fn held_local(&mut self, id: Id, rhs: &'a Expr) -> Option<Reg> {
        if self.seeded(|s| s.hold_always) || Self::writes_nothing(rhs) {
            self.direct(id)
        } else {
            None
        }
    }

    /// Whether evaluating `x` cannot write a local of this function: only an
    /// assignment, an update or a destructuring in this function writes one,
    /// since a closure that writes a local makes it captured. Bounded: a
    /// larger expression may write.
    pub(super) fn writes_nothing(x: &Expr) -> bool {
        let mut budget = WALK;
        Self::pure(x, &mut budget)
    }

    fn pure(x: &Expr, budget: &mut u32) -> bool {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        let key = |k: &Key, budget: &mut u32| match k {
            Key::Computed(k) => Self::pure(k, budget),
            _ => true,
        };
        match &x.kind {
            ExprKind::Number(_)
            | ExprKind::String(_)
            | ExprKind::Bool(_)
            | ExprKind::Null
            | ExprKind::Undefined
            | ExprKind::Local(_)
            | ExprKind::Global(_)
            | ExprKind::RegExp(..)
            | ExprKind::BigInt(_)
            | ExprKind::Function(_) => true,
            ExprKind::Member(o, k) | ExprKind::OptionalMember(o, k) => {
                Self::pure(o, budget) && key(k, budget)
            }
            ExprKind::Unary(_, a) | ExprKind::Spread(a) | ExprKind::Chain(a) => {
                Self::pure(a, budget)
            }
            ExprKind::Binary(_, a, b) => Self::pure(a, budget) && Self::pure(b, budget),
            ExprKind::Conditional(a, b, c) => {
                Self::pure(a, budget) && Self::pure(b, budget) && Self::pure(c, budget)
            }
            ExprKind::Call(c, args, _) | ExprKind::OptionalCall(c, args) => {
                Self::pure(c, budget) && args.iter().all(|a| Self::pure(a, budget))
            }
            ExprKind::Template(xs) | ExprKind::Sequence(xs) => {
                xs.iter().all(|a| Self::pure(a, budget))
            }
            ExprKind::Array(xs) => xs.iter().flatten().all(|a| Self::pure(a, budget)),
            _ => false,
        }
    }

    /// The bindings declared in the blocks of a function body outside a
    /// `switch`'s cases, which a fresh scope makes without a marker.
    pub(super) fn declared_in(body: &[Stmt], out: &mut std::collections::BTreeSet<Id>) {
        for s in body {
            Self::declared_stmt(s, out);
        }
    }

    fn declared_stmt(s: &Stmt, out: &mut std::collections::BTreeSet<Id>) {
        match &s.kind {
            StmtKind::Decl(ds, false) => {
                for (p, _) in ds {
                    Self::pattern_ids(p, out);
                }
            }
            StmtKind::Block(ss) => Self::declared_in(ss, out),
            StmtKind::If(_, yes, no) => {
                Self::declared_stmt(yes, out);
                if let Some(no) = no {
                    Self::declared_stmt(no, out);
                }
            }
            StmtKind::Loop { init, body, .. } => {
                if let Some(init) = init {
                    Self::declared_stmt(init, out);
                }
                Self::declared_stmt(body, out);
            }
            StmtKind::ForOf(p, _, body, fresh, _) => {
                if *fresh {
                    Self::pattern_ids(p, out);
                }
                Self::declared_stmt(body, out);
            }
            StmtKind::ForIn(target, _, body) => {
                if let ForInTarget::Binding(p, true) = target {
                    Self::pattern_ids(p, out);
                }
                Self::declared_stmt(body, out);
            }
            StmtKind::Label(_, s) => Self::declared_stmt(s, out),
            StmtKind::Switch(_, cases) => {
                for s in cases.iter().flat_map(|(_, ss)| ss) {
                    if !matches!(s.kind, StmtKind::Decl(..)) {
                        Self::declared_stmt(s, out);
                    }
                }
            }
            StmtKind::Try(body, catch, finally) => {
                Self::declared_in(body, out);
                if let Some((p, ss)) = catch {
                    if let Some(p) = p {
                        Self::pattern_ids(p, out);
                    }
                    Self::declared_in(ss, out);
                }
                if let Some(ss) = finally {
                    Self::declared_in(ss, out);
                }
            }
            _ => {}
        }
    }

    fn pattern_ids(p: &Pattern, out: &mut std::collections::BTreeSet<Id>) {
        match &p.kind {
            PatternKind::Id(id) => {
                out.insert(*id);
            }
            PatternKind::Default(p, _) => Self::pattern_ids(p, out),
            PatternKind::Array(items, rest) => {
                for p in items.iter().flatten().chain(rest.as_deref()) {
                    Self::pattern_ids(p, out);
                }
            }
            PatternKind::Object(fields, rest) => {
                for p in fields.iter().map(|(_, p)| p).chain(rest.as_deref()) {
                    Self::pattern_ids(p, out);
                }
            }
            PatternKind::Reference(_) => {}
        }
    }
}
