//! Identifies captured local bindings that can be copied by value into
//! closures instead of heap-allocated as mutable `Cell` records.
//!
//! A captured non-global symbol `id` does not need a cell if:
//! 1. It is never mutated after its single initialization (`Assign`, `Update`,
//!    `Destructure`, `PatternKind::Reference`, `ForInTarget::Assignment`,
//!    multiple declarations, `var` in a loop or without initializer, hoisted
//!    function declarations, derived-class `this`, `arguments`, or class
//!    hidden bindings).
//! 2. Every closure or class expression that captures `id` (directly or
//!    transitively) is only created at program points where `id` is already
//!    definitely initialized in its owning scope.
use exact_js_syntax::hir::*;
use std::collections::HashSet;

pub(super) struct BindingAnalysis {
    pub(super) needs_cell: Vec<bool>,
    pub(super) needs_tdz: Vec<bool>,
}

pub(super) fn analyze(module: &Module, bodies: &[(Id, &[Stmt])]) -> BindingAnalysis {
    let n = module.symbols.len();
    let mut analyzer = Analyzer {
        symbols: &module.symbols,
        needs_cell: vec![false; n],
        needs_tdz: vec![false; n],
        decl_writes: vec![0; n],
        loop_depth: 0,
    };
    for &(_, body) in bodies {
        analyzer.scan_stmts(body);
    }
    for &(scope, body) in bodies {
        let mut init = HashSet::new();
        analyzer.check_block(body, scope, &mut init);
    }
    // Only captured non-global symbols ever use cells; lexical globals keep TDZ checks.
    for (i, sym) in module.symbols.iter().enumerate() {
        if !sym.captured || sym.global {
            analyzer.needs_cell[i] = false;
        }
        if !sym.lexical {
            analyzer.needs_tdz[i] = false;
        } else if sym.global {
            analyzer.needs_tdz[i] = true;
        }
    }
    BindingAnalysis {
        needs_cell: analyzer.needs_cell,
        needs_tdz: analyzer.needs_tdz,
    }
}

struct Analyzer<'a> {
    symbols: &'a [Symbol],
    needs_cell: Vec<bool>,
    needs_tdz: Vec<bool>,
    decl_writes: Vec<u32>,
    loop_depth: usize,
}

impl<'a> Analyzer<'a> {
    fn mark_cell(&mut self, id: Id) {
        self.needs_cell[id] = true;
    }

    fn mark_tdz(&mut self, id: Id) {
        self.needs_tdz[id] = true;
    }

    fn check_tdz_use(&mut self, id: Id, scope: Id, init: &HashSet<Id>) {
        let sym = &self.symbols[id];
        if !sym.lexical {
            return;
        }
        if sym.global || (sym.owner == scope && !init.contains(&id)) {
            self.needs_tdz[id] = true;
        }
    }

    fn record_decl_write(&mut self, id: Id, force_cell: bool) {
        self.decl_writes[id] = self.decl_writes[id].saturating_add(1);
        if self.decl_writes[id] > 1 || force_cell {
            self.needs_cell[id] = true;
        }
    }

    // ---- Pass 1: global mutation and multi-write scan ----

    fn scan_stmts(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            self.scan_stmt(s);
        }
    }

    fn scan_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Empty | StmtKind::Break(_) | StmtKind::Continue(_) => {}
            StmtKind::Block(ss) => self.scan_stmts(ss),
            StmtKind::Expr(e) | StmtKind::Throw(e) => self.scan_expr(e),
            StmtKind::Return(e) => {
                if let Some(e) = e {
                    self.scan_expr(e);
                }
            }
            StmtKind::Decl(ds, is_var) => {
                for (pat, init) in ds {
                    if let Some(e) = init {
                        self.scan_expr(e);
                    }
                    let force = *is_var && (self.loop_depth > 0 || init.is_none());
                    self.scan_pattern(pat, false, force);
                }
            }
            StmtKind::Function(id, fun) => {
                self.mark_cell(*id);
                self.mark_tdz(*id);
                self.scan_fn(fun);
            }
            StmtKind::If(c, yes, no) => {
                self.scan_expr(c);
                self.scan_stmt(yes);
                if let Some(no) = no {
                    self.scan_stmt(no);
                }
            }
            StmtKind::Loop {
                init,
                test,
                update,
                body,
                post: _,
            } => {
                if let Some(init) = init {
                    self.scan_stmt(init);
                }
                self.loop_depth += 1;
                if let Some(test) = test {
                    self.scan_expr(test);
                }
                self.scan_stmt(body);
                if let Some(update) = update {
                    self.scan_expr(update);
                }
                self.loop_depth -= 1;
            }
            StmtKind::ForOf(pat, src, body, fresh, _) => {
                self.scan_expr(src);
                self.loop_depth += 1;
                self.scan_pattern(pat, false, !*fresh);
                self.scan_stmt(body);
                self.loop_depth -= 1;
            }
            StmtKind::ForIn(target, src, body) => {
                self.scan_expr(src);
                self.loop_depth += 1;
                match target {
                    ForInTarget::Binding(pat, fresh) => self.scan_pattern(pat, false, !*fresh),
                    ForInTarget::Assignment(e) => {
                        if let ExprKind::Local(id) = e.kind {
                            self.mark_cell(id);
                        }
                        self.scan_expr(e);
                    }
                }
                self.scan_stmt(body);
                self.loop_depth -= 1;
            }
            StmtKind::Switch(disc, cases) => {
                self.scan_expr(disc);
                for (test, ss) in cases {
                    if let Some(e) = test {
                        self.scan_expr(e);
                    }
                    self.scan_stmts(ss);
                }
            }
            StmtKind::Label(_, s) => self.scan_stmt(s),
            StmtKind::Try(body, catch, finally) => {
                self.scan_stmts(body);
                if let Some((pat, ss)) = catch {
                    if let Some(p) = pat {
                        self.scan_pattern(p, false, false);
                    }
                    self.scan_stmts(ss);
                }
                if let Some(ss) = finally {
                    self.scan_stmts(ss);
                }
            }
        }
    }

    fn scan_pattern(&mut self, pat: &Pattern, is_destructure_assign: bool, force_cell: bool) {
        match &pat.kind {
            PatternKind::Id(id) => {
                if is_destructure_assign {
                    self.mark_cell(*id);
                } else {
                    self.record_decl_write(*id, force_cell);
                }
            }
            PatternKind::Object(fields, rest) => {
                for (k, p) in fields {
                    self.scan_key(k);
                    self.scan_pattern(p, is_destructure_assign, force_cell);
                }
                if let Some(rest) = rest {
                    self.scan_pattern(rest, is_destructure_assign, force_cell);
                }
            }
            PatternKind::Array(items, rest) => {
                for item in items.iter().flatten() {
                    self.scan_pattern(item, is_destructure_assign, force_cell);
                }
                if let Some(rest) = rest {
                    self.scan_pattern(rest, is_destructure_assign, force_cell);
                }
            }
            PatternKind::Default(p, init) => {
                self.scan_expr(init);
                self.scan_pattern(p, is_destructure_assign, force_cell);
            }
            PatternKind::Reference(e) => {
                if let ExprKind::Local(id) = e.kind {
                    self.mark_cell(id);
                }
                self.scan_expr(e);
            }
        }
    }

    fn scan_key(&mut self, key: &Key) {
        match key {
            Key::Named(_) | Key::Private(_) => {}
            Key::Computed(e) => self.scan_expr(e),
        }
    }

    fn scan_fn(&mut self, fun: &Function) {
        if fun.derived_constructor {
            if let Some(id) = fun.receiver {
                self.mark_cell(id);
            }
        }
        if let Some(id) = fun.arguments {
            self.mark_cell(id);
        }
        let saved_loop = self.loop_depth;
        self.loop_depth = 0;
        for p in &fun.params {
            self.scan_pattern(p, false, false);
        }
        if let Some(rest) = &fun.rest {
            self.scan_pattern(rest, false, false);
        }
        self.scan_stmts(&fun.body);
        self.loop_depth = saved_loop;
    }

    fn scan_class(&mut self, class: &Class) {
        if let Some(id) = class.binding {
            self.mark_cell(id);
            self.mark_tdz(id);
        }
        self.mark_cell(class.prototype);
        self.mark_tdz(class.prototype);
        self.mark_cell(class.value);
        self.mark_tdz(class.value);
        if let Some((id, expr)) = &class.heritage {
            self.mark_cell(*id);
            self.mark_tdz(*id);
            self.scan_expr(expr);
        }
        for &(_, id) in &class.private_names {
            self.mark_cell(id);
            self.mark_tdz(id);
        }
        if let Some(ctor) = &class.constructor {
            self.scan_fn(ctor);
        }
        if let Some(init) = &class.initializer {
            self.scan_fn(init);
        }
        for elem in &class.elements {
            match elem {
                ClassElement::Method { key, function, .. } => {
                    self.scan_key(key);
                    self.scan_fn(function);
                }
                ClassElement::Field {
                    key,
                    captured_key,
                    static_value,
                } => {
                    if let Some(id) = captured_key {
                        self.mark_cell(*id);
                    }
                    self.scan_key(key);
                    if let Some(val) = static_value {
                        self.scan_expr(val);
                    }
                }
                ClassElement::Block(ss) => self.scan_stmts(ss),
            }
        }
    }

    fn scan_expr(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Number(_)
            | ExprKind::String(_)
            | ExprKind::Bool(_)
            | ExprKind::Null
            | ExprKind::Undefined
            | ExprKind::Local(_)
            | ExprKind::Global(_)
            | ExprKind::CheckedThis(_)
            | ExprKind::RegExp(..)
            | ExprKind::BigInt(_) => {}
            ExprKind::Function(fun) => self.scan_fn(fun),
            ExprKind::Class(class) => self.scan_class(class),
            ExprKind::Object(entries) => {
                for entry in entries {
                    match entry {
                        ObjectEntry::Property(k, v, _) => {
                            self.scan_key(k);
                            self.scan_expr(v);
                        }
                        ObjectEntry::Spread(e) | ObjectEntry::Prototype(e) => self.scan_expr(e),
                    }
                }
            }
            ExprKind::Array(items) => {
                for item in items.iter().flatten() {
                    self.scan_expr(item);
                }
            }
            ExprKind::Spread(e)
            | ExprKind::Await(e)
            | ExprKind::Chain(e)
            | ExprKind::Unary(_, e)
            | ExprKind::PrivateIn(_, e) => self.scan_expr(e),
            ExprKind::Yield(e, _) => {
                if let Some(e) = e {
                    self.scan_expr(e);
                }
            }
            ExprKind::DynamicImport { options, .. } => {
                if let Some(e) = options {
                    self.scan_expr(e);
                }
            }
            ExprKind::SuperMember(a, b, k) => {
                self.scan_expr(a);
                self.scan_expr(b);
                self.scan_key(k);
            }
            ExprKind::SuperCall { receiver, args, .. } => {
                self.mark_cell(*receiver);
                for a in args {
                    self.scan_expr(a);
                }
            }
            ExprKind::DefineField(obj, k, val) => {
                self.scan_expr(obj);
                self.scan_key(k);
                self.scan_expr(val);
            }
            ExprKind::Member(obj, k) | ExprKind::OptionalMember(obj, k) => {
                self.scan_expr(obj);
                self.scan_key(k);
            }
            ExprKind::Call(callee, args, _) | ExprKind::OptionalCall(callee, args) => {
                self.scan_expr(callee);
                for a in args {
                    self.scan_expr(a);
                }
            }
            ExprKind::Binary(_, a, b) => {
                self.scan_expr(a);
                self.scan_expr(b);
            }
            ExprKind::Update(_, lhs, _) => {
                if let ExprKind::Local(id) = lhs.kind {
                    self.mark_cell(id);
                }
                self.scan_expr(lhs);
            }
            ExprKind::Assign(_, lhs, rhs) => {
                if let ExprKind::Local(id) = lhs.kind {
                    self.mark_cell(id);
                }
                self.scan_expr(lhs);
                self.scan_expr(rhs);
            }
            ExprKind::Destructure(pat, rhs) => {
                self.scan_expr(rhs);
                self.scan_pattern(pat, true, true);
            }
            ExprKind::Conditional(c, a, b) => {
                self.scan_expr(c);
                self.scan_expr(a);
                self.scan_expr(b);
            }
            ExprKind::Sequence(xs) | ExprKind::Template(xs) => {
                for x in xs {
                    self.scan_expr(x);
                }
            }
            ExprKind::TaggedTemplate(tag, _, xs) => {
                self.scan_expr(tag);
                for x in xs {
                    self.scan_expr(x);
                }
            }
        }
    }

    // ---- Pass 2: forward definite-initialization check ----

    fn check_fn(&mut self, fun: &Function) {
        let scope = fun.scope;
        let mut init = HashSet::new();
        if !fun.derived_constructor {
            if let Some(id) = fun.receiver {
                if self.symbols[id].owner == scope {
                    init.insert(id);
                }
            }
        }
        if let Some(id) = fun.name {
            if self.symbols[id].owner == scope {
                init.insert(id);
            }
        }
        if let Some(id) = fun.new_target {
            if self.symbols[id].owner == scope {
                init.insert(id);
            }
        }
        for p in &fun.params {
            self.check_pattern_decl(p, scope, &mut init);
        }
        if let Some(rest) = &fun.rest {
            self.check_pattern_decl(rest, scope, &mut init);
        }
        self.check_block(&fun.body, scope, &mut init);
    }

    fn check_block(&mut self, stmts: &[Stmt], scope: Id, init: &mut HashSet<Id>) {
        // Matches `scope()`: hoisted function declarations are instantiated at
        // block entry before any `Decl` in the block runs.
        for s in stmts {
            if let StmtKind::Function(_, fun) = &s.kind {
                self.verify_closure_captures_fn(fun, scope, init);
                self.check_fn(fun);
            }
        }
        for s in stmts {
            if !matches!(s.kind, StmtKind::Function(..)) {
                self.check_stmt(s, scope, init);
            }
        }
    }

    fn check_stmt(&mut self, stmt: &Stmt, scope: Id, init: &mut HashSet<Id>) {
        match &stmt.kind {
            StmtKind::Empty | StmtKind::Break(_) | StmtKind::Continue(_) => {}
            StmtKind::Function(_, fun) => {
                self.verify_closure_captures_fn(fun, scope, init);
                self.check_fn(fun);
            }
            StmtKind::Block(ss) => self.check_block(ss, scope, init),
            StmtKind::Expr(e) | StmtKind::Throw(e) => self.check_expr(e, scope, init),
            StmtKind::Return(e) => {
                if let Some(e) = e {
                    self.check_expr(e, scope, init);
                }
            }
            StmtKind::Decl(ds, is_var) => {
                for (pat, init_expr) in ds {
                    if let Some(e) = init_expr {
                        self.check_expr(e, scope, init);
                    }
                    if !(*is_var && init_expr.is_none()) {
                        self.check_pattern_decl(pat, scope, init);
                    }
                }
            }
            StmtKind::If(c, yes, no) => {
                self.check_expr(c, scope, init);
                let mut yes_init = init.clone();
                self.check_stmt(yes, scope, &mut yes_init);
                if let Some(no) = no {
                    let mut no_init = init.clone();
                    self.check_stmt(no, scope, &mut no_init);
                    for id in yes_init {
                        if no_init.contains(&id) {
                            init.insert(id);
                        }
                    }
                }
            }
            StmtKind::Loop {
                init: linit,
                test,
                update,
                body,
                post: _,
            } => {
                let mut loop_init = init.clone();
                if let Some(s) = linit {
                    self.check_stmt(s, scope, &mut loop_init);
                }
                if let Some(e) = test {
                    self.check_expr(e, scope, &mut loop_init.clone());
                }
                self.check_stmt(body, scope, &mut loop_init.clone());
                if let Some(e) = update {
                    self.check_expr(e, scope, &mut loop_init.clone());
                }
            }
            StmtKind::ForOf(pat, src, body, _, _) => {
                self.check_expr(src, scope, init);
                let mut body_init = init.clone();
                self.check_pattern_decl(pat, scope, &mut body_init);
                self.check_stmt(body, scope, &mut body_init);
            }
            StmtKind::ForIn(target, src, body) => {
                self.check_expr(src, scope, init);
                let mut body_init = init.clone();
                match target {
                    ForInTarget::Binding(pat, _) => {
                        self.check_pattern_decl(pat, scope, &mut body_init);
                    }
                    ForInTarget::Assignment(e) => self.check_expr(e, scope, &mut body_init),
                }
                self.check_stmt(body, scope, &mut body_init);
            }
            StmtKind::Switch(disc, cases) => {
                self.check_expr(disc, scope, init);
                // Switch hoists all case-level function declarations before any case body.
                for (_, ss) in cases {
                    for s in ss {
                        if let StmtKind::Function(_, fun) = &s.kind {
                            self.verify_closure_captures_fn(fun, scope, init);
                            self.check_fn(fun);
                        }
                    }
                }
                for (test, ss) in cases {
                    if let Some(e) = test {
                        self.check_expr(e, scope, &mut init.clone());
                    }
                    let mut case_init = init.clone();
                    for s in ss {
                        if !matches!(s.kind, StmtKind::Function(..)) {
                            self.check_stmt(s, scope, &mut case_init);
                        }
                    }
                }
            }
            StmtKind::Label(_, s) => self.check_stmt(s, scope, init),
            StmtKind::Try(body, catch, finally) => {
                self.check_block(body, scope, &mut init.clone());
                if let Some((pat, ss)) = catch {
                    let mut catch_init = init.clone();
                    if let Some(p) = pat {
                        self.check_pattern_decl(p, scope, &mut catch_init);
                    }
                    self.check_block(ss, scope, &mut catch_init);
                }
                if let Some(ss) = finally {
                    self.check_block(ss, scope, &mut init.clone());
                }
            }
        }
    }

    fn check_pattern_decl(&mut self, pat: &Pattern, scope: Id, init: &mut HashSet<Id>) {
        match &pat.kind {
            PatternKind::Id(id) => {
                if self.symbols[*id].owner == scope {
                    init.insert(*id);
                }
            }
            PatternKind::Object(fields, rest) => {
                for (k, p) in fields {
                    self.check_key(k, scope, init);
                    self.check_pattern_decl(p, scope, init);
                }
                if let Some(rest) = rest {
                    self.check_pattern_decl(rest, scope, init);
                }
            }
            PatternKind::Array(items, rest) => {
                for item in items.iter().flatten() {
                    self.check_pattern_decl(item, scope, init);
                }
                if let Some(rest) = rest {
                    self.check_pattern_decl(rest, scope, init);
                }
            }
            PatternKind::Default(p, default_expr) => {
                // Default expression runs before binding `p`, and only conditionally.
                self.check_expr(default_expr, scope, &mut init.clone());
                self.check_pattern_decl(p, scope, init);
            }
            PatternKind::Reference(e) => self.check_expr(e, scope, init),
        }
    }

    fn check_key(&mut self, key: &Key, scope: Id, init: &mut HashSet<Id>) {
        match key {
            Key::Named(_) | Key::Private(_) => {}
            Key::Computed(e) => self.check_expr(e, scope, init),
        }
    }

    fn check_expr(&mut self, expr: &Expr, scope: Id, init: &mut HashSet<Id>) {
        match &expr.kind {
            ExprKind::Number(_)
            | ExprKind::String(_)
            | ExprKind::Bool(_)
            | ExprKind::Null
            | ExprKind::Undefined
            | ExprKind::Global(_)
            | ExprKind::CheckedThis(_)
            | ExprKind::RegExp(..)
            | ExprKind::BigInt(_) => {}
            ExprKind::Local(id) => self.check_tdz_use(*id, scope, init),
            ExprKind::Function(fun) => {
                self.verify_closure_captures_fn(fun, scope, init);
                self.check_fn(fun);
            }
            ExprKind::Class(class) => {
                self.verify_closure_captures_class(class, scope, init);
                if let Some((_, heritage)) = &class.heritage {
                    self.check_expr(heritage, scope, init);
                }
                if let Some(ctor) = &class.constructor {
                    self.check_fn(ctor);
                }
                if let Some(initializer) = &class.initializer {
                    self.check_fn(initializer);
                }
                for elem in &class.elements {
                    match elem {
                        ClassElement::Method { key, function, .. } => {
                            self.check_key(key, scope, init);
                            self.check_fn(function);
                        }
                        ClassElement::Field {
                            key, static_value, ..
                        } => {
                            self.check_key(key, scope, init);
                            if let Some(val) = static_value {
                                self.check_expr(val, scope, init);
                            }
                        }
                        ClassElement::Block(ss) => {
                            self.check_block(ss, scope, &mut init.clone());
                        }
                    }
                }
            }
            ExprKind::Object(entries) => {
                for entry in entries {
                    match entry {
                        ObjectEntry::Property(k, v, _) => {
                            self.check_key(k, scope, init);
                            self.check_expr(v, scope, init);
                        }
                        ObjectEntry::Spread(e) | ObjectEntry::Prototype(e) => {
                            self.check_expr(e, scope, init);
                        }
                    }
                }
            }
            ExprKind::Array(items) => {
                for item in items.iter().flatten() {
                    self.check_expr(item, scope, init);
                }
            }
            ExprKind::Spread(e)
            | ExprKind::Await(e)
            | ExprKind::Chain(e)
            | ExprKind::Unary(_, e)
            | ExprKind::PrivateIn(_, e) => self.check_expr(e, scope, init),
            ExprKind::Yield(e, _) => {
                if let Some(e) = e {
                    self.check_expr(e, scope, init);
                }
            }
            ExprKind::DynamicImport { options, .. } => {
                if let Some(e) = options {
                    self.check_expr(e, scope, init);
                }
            }
            ExprKind::SuperMember(a, b, k) => {
                self.check_expr(a, scope, init);
                self.check_expr(b, scope, init);
                self.check_key(k, scope, init);
            }
            ExprKind::SuperCall { args, .. } => {
                for a in args {
                    self.check_expr(a, scope, init);
                }
            }
            ExprKind::DefineField(obj, k, val) => {
                self.check_expr(obj, scope, init);
                self.check_key(k, scope, init);
                self.check_expr(val, scope, init);
            }
            ExprKind::Member(obj, k) | ExprKind::OptionalMember(obj, k) => {
                self.check_expr(obj, scope, init);
                self.check_key(k, scope, init);
            }
            ExprKind::Call(callee, args, _) | ExprKind::OptionalCall(callee, args) => {
                self.check_expr(callee, scope, init);
                for a in args {
                    self.check_expr(a, scope, init);
                }
            }
            ExprKind::Binary(op, a, b) => {
                self.check_expr(a, scope, init);
                if matches!(op.as_str(), "&&" | "||" | "??") {
                    self.check_expr(b, scope, &mut init.clone());
                } else {
                    self.check_expr(b, scope, init);
                }
            }
            ExprKind::Update(_, lhs, _) => self.check_expr(lhs, scope, init),
            ExprKind::Assign(_, lhs, rhs) => {
                self.check_expr(lhs, scope, init);
                self.check_expr(rhs, scope, init);
            }
            ExprKind::Destructure(pat, rhs) => {
                self.check_expr(rhs, scope, init);
                self.check_pattern_decl(pat, scope, &mut init.clone());
            }
            ExprKind::Conditional(c, a, b) => {
                self.check_expr(c, scope, init);
                self.check_expr(a, scope, &mut init.clone());
                self.check_expr(b, scope, &mut init.clone());
            }
            ExprKind::Sequence(xs) | ExprKind::Template(xs) => {
                for x in xs {
                    self.check_expr(x, scope, init);
                }
            }
            ExprKind::TaggedTemplate(tag, _, xs) => {
                self.check_expr(tag, scope, init);
                for x in xs {
                    self.check_expr(x, scope, init);
                }
            }
        }
    }

    // ---- Free capture collector for nested closures/classes ----

    fn verify_closure_captures_fn(&mut self, fun: &Function, owner_scope: Id, init: &HashSet<Id>) {
        let mut refs = Vec::new();
        collect_fn_refs(fun, &mut refs);
        for id in refs {
            let sym = &self.symbols[id];
            if sym.captured && !sym.global && sym.owner == owner_scope && !init.contains(&id) {
                self.needs_cell[id] = true;
                self.needs_tdz[id] = true;
            }
        }
    }

    fn verify_closure_captures_class(
        &mut self,
        class: &Class,
        owner_scope: Id,
        init: &HashSet<Id>,
    ) {
        let mut refs = Vec::new();
        collect_class_refs(class, &mut refs);
        for id in refs {
            let sym = &self.symbols[id];
            if sym.captured && !sym.global && sym.owner == owner_scope && !init.contains(&id) {
                self.needs_cell[id] = true;
                self.needs_tdz[id] = true;
            }
        }
    }
}

fn collect_fn_refs(fun: &Function, out: &mut Vec<Id>) {
    for p in &fun.params {
        collect_pattern_refs(p, out);
    }
    if let Some(rest) = &fun.rest {
        collect_pattern_refs(rest, out);
    }
    collect_stmts_refs(&fun.body, out);
}

fn collect_class_refs(class: &Class, out: &mut Vec<Id>) {
    if let Some((_, e)) = &class.heritage {
        collect_expr_refs(e, out);
    }
    if let Some(ctor) = &class.constructor {
        collect_fn_refs(ctor, out);
    }
    if let Some(init) = &class.initializer {
        collect_fn_refs(init, out);
    }
    for elem in &class.elements {
        match elem {
            ClassElement::Method { key, function, .. } => {
                collect_key_refs(key, out);
                collect_fn_refs(function, out);
            }
            ClassElement::Field {
                key, static_value, ..
            } => {
                collect_key_refs(key, out);
                if let Some(val) = static_value {
                    collect_expr_refs(val, out);
                }
            }
            ClassElement::Block(ss) => collect_stmts_refs(ss, out),
        }
    }
}

fn collect_stmts_refs(stmts: &[Stmt], out: &mut Vec<Id>) {
    for s in stmts {
        collect_stmt_refs(s, out);
    }
}

fn collect_stmt_refs(stmt: &Stmt, out: &mut Vec<Id>) {
    match &stmt.kind {
        StmtKind::Empty | StmtKind::Break(_) | StmtKind::Continue(_) => {}
        StmtKind::Block(ss) => collect_stmts_refs(ss, out),
        StmtKind::Expr(e) | StmtKind::Throw(e) => collect_expr_refs(e, out),
        StmtKind::Return(e) => {
            if let Some(e) = e {
                collect_expr_refs(e, out);
            }
        }
        StmtKind::Decl(ds, _) => {
            for (pat, init) in ds {
                if let Some(e) = init {
                    collect_expr_refs(e, out);
                }
                collect_pattern_refs(pat, out);
            }
        }
        StmtKind::Function(id, fun) => {
            out.push(*id);
            collect_fn_refs(fun, out);
        }
        StmtKind::If(c, yes, no) => {
            collect_expr_refs(c, out);
            collect_stmt_refs(yes, out);
            if let Some(no) = no {
                collect_stmt_refs(no, out);
            }
        }
        StmtKind::Loop {
            init,
            test,
            update,
            body,
            post: _,
        } => {
            if let Some(init) = init {
                collect_stmt_refs(init, out);
            }
            if let Some(test) = test {
                collect_expr_refs(test, out);
            }
            collect_stmt_refs(body, out);
            if let Some(update) = update {
                collect_expr_refs(update, out);
            }
        }
        StmtKind::ForOf(pat, src, body, _, _) => {
            collect_expr_refs(src, out);
            collect_pattern_refs(pat, out);
            collect_stmt_refs(body, out);
        }
        StmtKind::ForIn(target, src, body) => {
            collect_expr_refs(src, out);
            match target {
                ForInTarget::Binding(pat, _) => collect_pattern_refs(pat, out),
                ForInTarget::Assignment(e) => collect_expr_refs(e, out),
            }
            collect_stmt_refs(body, out);
        }
        StmtKind::Switch(disc, cases) => {
            collect_expr_refs(disc, out);
            for (test, ss) in cases {
                if let Some(e) = test {
                    collect_expr_refs(e, out);
                }
                collect_stmts_refs(ss, out);
            }
        }
        StmtKind::Label(_, s) => collect_stmt_refs(s, out),
        StmtKind::Try(body, catch, finally) => {
            collect_stmts_refs(body, out);
            if let Some((pat, ss)) = catch {
                if let Some(p) = pat {
                    collect_pattern_refs(p, out);
                }
                collect_stmts_refs(ss, out);
            }
            if let Some(ss) = finally {
                collect_stmts_refs(ss, out);
            }
        }
    }
}

fn collect_pattern_refs(pat: &Pattern, out: &mut Vec<Id>) {
    match &pat.kind {
        PatternKind::Id(id) => out.push(*id),
        PatternKind::Object(fields, rest) => {
            for (k, p) in fields {
                collect_key_refs(k, out);
                collect_pattern_refs(p, out);
            }
            if let Some(rest) = rest {
                collect_pattern_refs(rest, out);
            }
        }
        PatternKind::Array(items, rest) => {
            for item in items.iter().flatten() {
                collect_pattern_refs(item, out);
            }
            if let Some(rest) = rest {
                collect_pattern_refs(rest, out);
            }
        }
        PatternKind::Default(p, e) => {
            collect_expr_refs(e, out);
            collect_pattern_refs(p, out);
        }
        PatternKind::Reference(e) => collect_expr_refs(e, out),
    }
}

fn collect_key_refs(key: &Key, out: &mut Vec<Id>) {
    match key {
        Key::Named(_) => {}
        Key::Private(id) => out.push(*id),
        Key::Computed(e) => collect_expr_refs(e, out),
    }
}

fn collect_expr_refs(expr: &Expr, out: &mut Vec<Id>) {
    match &expr.kind {
        ExprKind::Number(_)
        | ExprKind::String(_)
        | ExprKind::Bool(_)
        | ExprKind::Null
        | ExprKind::Undefined
        | ExprKind::Global(_)
        | ExprKind::RegExp(..)
        | ExprKind::BigInt(_) => {}
        ExprKind::Local(id) | ExprKind::CheckedThis(id) => out.push(*id),
        ExprKind::PrivateIn(id, e) => {
            out.push(*id);
            collect_expr_refs(e, out);
        }
        ExprKind::Function(fun) => collect_fn_refs(fun, out),
        ExprKind::Class(class) => collect_class_refs(class, out),
        ExprKind::Object(entries) => {
            for entry in entries {
                match entry {
                    ObjectEntry::Property(k, v, _) => {
                        collect_key_refs(k, out);
                        collect_expr_refs(v, out);
                    }
                    ObjectEntry::Spread(e) | ObjectEntry::Prototype(e) => {
                        collect_expr_refs(e, out);
                    }
                }
            }
        }
        ExprKind::Array(items) => {
            for item in items.iter().flatten() {
                collect_expr_refs(item, out);
            }
        }
        ExprKind::Spread(e) | ExprKind::Await(e) | ExprKind::Chain(e) | ExprKind::Unary(_, e) => {
            collect_expr_refs(e, out)
        }
        ExprKind::Yield(e, _) => {
            if let Some(e) = e {
                collect_expr_refs(e, out);
            }
        }
        ExprKind::DynamicImport { options, .. } => {
            if let Some(e) = options {
                collect_expr_refs(e, out);
            }
        }
        ExprKind::SuperMember(a, b, k) => {
            collect_expr_refs(a, out);
            collect_expr_refs(b, out);
            collect_key_refs(k, out);
        }
        ExprKind::SuperCall {
            parent,
            receiver,
            new_target,
            class,
            args,
        } => {
            out.extend([*parent, *receiver, *new_target, *class]);
            for a in args {
                collect_expr_refs(a, out);
            }
        }
        ExprKind::DefineField(obj, k, val) => {
            collect_expr_refs(obj, out);
            collect_key_refs(k, out);
            collect_expr_refs(val, out);
        }
        ExprKind::Member(obj, k) | ExprKind::OptionalMember(obj, k) => {
            collect_expr_refs(obj, out);
            collect_key_refs(k, out);
        }
        ExprKind::Call(callee, args, _) | ExprKind::OptionalCall(callee, args) => {
            collect_expr_refs(callee, out);
            for a in args {
                collect_expr_refs(a, out);
            }
        }
        ExprKind::Binary(_, a, b) | ExprKind::Assign(_, a, b) => {
            collect_expr_refs(a, out);
            collect_expr_refs(b, out);
        }
        ExprKind::Update(_, e, _) => collect_expr_refs(e, out),
        ExprKind::Destructure(pat, rhs) => {
            collect_expr_refs(rhs, out);
            collect_pattern_refs(pat, out);
        }
        ExprKind::Conditional(c, a, b) => {
            collect_expr_refs(c, out);
            collect_expr_refs(a, out);
            collect_expr_refs(b, out);
        }
        ExprKind::Sequence(xs) | ExprKind::Template(xs) => {
            for x in xs {
                collect_expr_refs(x, out);
            }
        }
        ExprKind::TaggedTemplate(tag, _, xs) => {
            collect_expr_refs(tag, out);
            for x in xs {
                collect_expr_refs(x, out);
            }
        }
    }
}
