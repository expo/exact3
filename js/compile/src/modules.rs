//! A bundled graph shares one bytecode artifact. The realm's global slots
//! hold the bindings, namespace objects and evaluation state of its modules.
use super::*;
use exact_js_syntax::modules::{Graph, Part};

pub(super) struct GraphSlots<'a> {
    graph: &'a Graph,
    imports: BTreeMap<usize, u32>,
    harness: BTreeMap<&'a str, Id>,
    /// Each top-level function declaration's module component, by binding:
    /// the bindings a host may call before or after evaluation.
    declared: BTreeMap<Id, Component>,
}

/// A module's evaluator and its own started flag and completion, and the
/// slots its strongly connected component shares: the component's state
/// (complete or failed), its completion or cached error, and how many of its
/// members are evaluating.
#[derive(Clone, Copy)]
struct ModuleSlots {
    evaluate: u32,
    state: u32,
    completion: u32,
    asynchronous: bool,
    /// The module's own top-level await, before dependencies propagate.
    awaits: bool,
    component: Component,
}

#[derive(Clone, Copy)]
struct Component {
    state: u32,
    completion: u32,
    depth: u32,
}

/// The strongly connected components of the static import graph, as the
/// index of each part's component (Tarjan's algorithm).
fn components(graph: &Graph) -> Vec<usize> {
    struct Walk<'g> {
        graph: &'g Graph,
        index: Vec<Option<usize>>,
        low: Vec<usize>,
        stack: Vec<usize>,
        on_stack: Vec<bool>,
        component: Vec<usize>,
        next: usize,
        count: usize,
    }
    impl Walk<'_> {
        fn visit(&mut self, v: usize) {
            self.index[v] = Some(self.next);
            self.low[v] = self.next;
            self.next += 1;
            self.stack.push(v);
            self.on_stack[v] = true;
            let children: Vec<_> = self.graph.parts[v].dependencies().collect();
            for w in children {
                match self.index[w] {
                    None => {
                        self.visit(w);
                        self.low[v] = self.low[v].min(self.low[w]);
                    }
                    Some(i) if self.on_stack[w] => self.low[v] = self.low[v].min(i),
                    Some(_) => {}
                }
            }
            if Some(self.low[v]) == self.index[v] {
                while let Some(w) = self.stack.pop() {
                    self.on_stack[w] = false;
                    self.component[w] = self.count;
                    if w == v {
                        break;
                    }
                }
                self.count += 1;
            }
        }
    }
    let n = graph.parts.len();
    let mut walk = Walk {
        graph,
        index: vec![None; n],
        low: vec![0; n],
        stack: Vec::new(),
        on_stack: vec![false; n],
        component: vec![0; n],
        next: 0,
        count: 0,
    };
    for v in 0..n {
        if walk.index[v].is_none() {
            walk.visit(v);
        }
    }
    walk.component
}

/// The first module, in post-order of the static graph from `target`, that
/// fails to load or link: a dynamic import of `target` rejects with its
/// error before any module body runs (ECMA-262 §16.2.1.5.1 Link).
fn link_failure(graph: &Graph, target: usize) -> Option<&exact_js_syntax::Diagnostic> {
    fn walk<'g>(
        graph: &'g Graph,
        v: usize,
        seen: &mut Vec<bool>,
    ) -> Option<&'g exact_js_syntax::Diagnostic> {
        if std::mem::replace(&mut seen[v], true) {
            return None;
        }
        let part = &graph.parts[v];
        for child in part.dependencies() {
            if let Some(failure) = walk(graph, child, seen) {
                return Some(failure);
            }
        }
        part.failure.as_ref()
    }
    walk(graph, target, &mut vec![false; graph.parts.len()])
}

impl GraphSlots<'_> {
    pub(super) fn prelude_binding(&self, name: &str) -> Option<Id> {
        self.harness.get(name).copied()
    }
    /// The component state and cached error slots of the module declaring
    /// function `id`, or `None` if `id` is not a top-level function.
    pub(super) fn declared(&self, id: Id) -> Option<(u32, u32)> {
        self.declared.get(&id).map(|c| (c.state, c.completion))
    }
}

pub fn compile_graph(graph: &Graph, direct_exports: &[&str]) -> Result<BytecodeArtifact> {
    exact_js_syntax::nesting::on_large_stack(|| {
        Compiler::new(&graph.program)
            .graph(graph, direct_exports)
            .map(|(code, _)| code)
    })
}

impl<'a> Compiler<'a> {
    pub(super) fn graph_with_provenance(
        self,
        graph: &'a Graph,
    ) -> Result<(BytecodeArtifact, Provenance)> {
        self.graph(graph, &[])
            .map(|(code, map)| (code, map.unwrap()))
    }

    fn graph(
        mut self,
        graph: &'a Graph,
        direct_exports: &[&str],
    ) -> Result<(BytecodeArtifact, Option<Provenance>)> {
        let embedded: Vec<_> = graph.parts.iter().map(|part| part.name.as_str()).collect();
        crate::unlinked_platform(self.p.required_units, &embedded)?;
        let bodies: Vec<_> = graph
            .parts
            .iter()
            .map(|part| (part.root, part.body.as_slice()))
            .collect();
        let analysis = captures::analyze(self.m, &bodies);
        self.needs_cell = analysis.needs_cell;
        self.needs_tdz = analysis.needs_tdz;
        for (&from, to) in &graph.aliases {
            self.globals.insert(from, self.globals[to]);
        }
        let scope = graph.prelude.map(|index| graph.parts[index].root);
        let harness = graph
            .program
            .symbols
            .iter()
            .enumerate()
            .filter_map(|(id, symbol)| {
                (symbol.global && Some(symbol.owner) == scope).then_some((symbol.name.as_str(), id))
            })
            .collect();
        let membership = components(graph);
        let shared: Vec<_> = (0..membership.iter().max().map_or(0, |&m| m + 1))
            .map(|_| Component {
                state: self.module_slot(),
                completion: self.module_slot(),
                depth: self.module_slot(),
            })
            .collect();
        let mut parts: Vec<_> = graph
            .parts
            .iter()
            .zip(&membership)
            .map(|(part, &member)| ModuleSlots {
                evaluate: self.module_slot(),
                state: self.module_slot(),
                completion: self.module_slot(),
                asynchronous: part.asynchronous,
                awaits: part.asynchronous,
                component: shared[member],
            })
            .collect();
        loop {
            let mut changed = false;
            for (index, part) in graph.parts.iter().enumerate() {
                if !parts[index].asynchronous
                    && part.dependencies().any(|child| parts[child].asynchronous)
                {
                    parts[index].asynchronous = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let imports: BTreeMap<_, _> = graph
            .namespaces
            .iter()
            .map(|n| (n.target, self.module_slot()))
            .collect();
        let declared = graph
            .parts
            .iter()
            .zip(&parts)
            .flat_map(|(part, slots)| {
                part.body.iter().filter_map(move |stmt| match stmt.kind {
                    exact_js_syntax::hir::StmtKind::Function(id, _) => Some((id, slots.component)),
                    _ => None,
                })
            })
            .collect();
        self.graph = Some(GraphSlots {
            graph,
            imports: imports.clone(),
            harness,
            declared,
        });
        let mut actions = vec![self.instantiate_graph(graph, &parts, &imports, &shared)?];
        if let Some(prelude) = graph.prelude {
            actions.push(self.evaluate_root(parts[prelude])?);
        }
        actions.push(self.evaluate_root(parts[0])?);
        let cached = parts[0].asynchronous.then(|| self.module_slot());
        let init = self.initializer(&actions, cached)?;
        self.exports(init, direct_exports, cached.is_some())?;
        Ok((self.p, self.provenance))
    }

    fn module_slot(&mut self) -> u32 {
        let slot = self.p.globals;
        self.p.globals += 1;
        slot
    }

    fn instantiate_graph(
        &mut self,
        graph: &'a Graph,
        parts: &[ModuleSlots],
        imports: &BTreeMap<usize, u32>,
        shared: &[Component],
    ) -> Result<u32> {
        self.frames.push(Frame::new("", 0));
        for component in shared {
            let zero = self.number(0.);
            self.emit(Op::StoreGlobal, &[component.depth, zero]);
        }
        for (index, part) in graph.parts.iter().enumerate() {
            if part.failure.is_some() {
                continue;
            }
            let base = self.frame().next;
            self.part = index;
            self.scope(part.body.iter())?;
            if let Some(binding) = part.metadata {
                let meta = self.value(Op::NewObject, &[0]);
                let null = self.value(Op::LoadNull, &[]);
                self.call_core(b"\0protoLiteral", &[meta, null]);
                let url = self.text(format!("exact:/{}", part.name).as_bytes());
                self.set(meta, "url", url);
                self.write(binding, meta);
            }
            self.frame().next = base;
        }
        for (index, (part, slots)) in graph.parts.iter().zip(parts).enumerate() {
            let base = self.frame().next;
            self.part = index;
            let body = self.module_body(part, *slots)?;
            let mut seen = std::collections::BTreeSet::new();
            let deps: Vec<_> = part
                .dependencies()
                .filter(|id| seen.insert(*id))
                .map(|id| parts[id])
                .collect();
            let evaluate = self.module_evaluator(body, *slots, &deps)?;
            let closure = self.make_closure(evaluate, &[]);
            self.emit(Op::StoreGlobal, &[slots.evaluate, closure]);
            self.frame().next = base;
        }
        for namespace in &graph.namespaces {
            let base = self.regs(2 * namespace.exports.len() as u32);
            let mut exports: Vec<_> = namespace.exports.iter().collect();
            exports.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            for (i, (name, id)) in exports.into_iter().enumerate() {
                let name = self.text(name.as_bytes());
                let slot = self.number(f64::from(self.globals[id]));
                self.emit(Op::Move, &[base + 2 * i as u32, name]);
                self.emit(Op::Move, &[base + 2 * i as u32 + 1, slot]);
            }
            let obj = self.value(
                Op::NewModuleNamespace,
                &[base, 2 * namespace.exports.len() as u32],
            );
            self.write(namespace.binding, obj);
            let failure = link_failure(graph, namespace.target);
            let importer = self.importer(&parts[namespace.target], namespace.binding, failure)?;
            let closure = self.make_closure(importer, &[]);
            self.emit(Op::StoreGlobal, &[imports[&namespace.target], closure]);
            self.frame().next = base;
        }
        self.module_return();
        Ok(self.finish()?.0)
    }

    fn evaluate_root(&mut self, module: ModuleSlots) -> Result<u32> {
        self.frames.push(Frame::new("", 0));
        let result = self.evaluate_module(module);
        self.emit(Op::Return, &[result]);
        Ok(self.finish()?.0)
    }

    fn evaluate_module(&mut self, module: ModuleSlots) -> Reg {
        let thunk = self.value(Op::LoadGlobal, &[module.evaluate]);
        self.value(Op::Call, &[thunk, 0, 0])
    }

    /// A module's body, called with the dependencies still pending. An
    /// asynchronous body waits for all of them at once, so one that rejects
    /// rejects this module while another is still pending, and waits for
    /// nothing when none is pending.
    fn module_body(&mut self, part: &'a Part, slots: ModuleSlots) -> Result<u32> {
        let asynchronous = slots.asynchronous;
        self.frames.push(Frame::new("", 1));
        let waits = 0;
        if asynchronous {
            self.frame().asynchronous = true;
            self.call_core(b"\0asyncStart", &[]);
        }
        if let Some(error) = &part.failure {
            let value = self.failure_error(error);
            self.emit(Op::Throw, &[value]);
            return Ok(self.finish()?.0);
        }
        self.prepare(part.root);
        let start = self.pc();
        if asynchronous {
            let count = self.value(Op::ArrayLen, &[waits]);
            let none = self.jump(Op::JumpIfFalse, &[count]);
            let one = self.number(1.);
            let single = self.value(Op::StrictEq, &[count, one]);
            let many = self.jump(Op::JumpIfFalse, &[single]);
            let zero = self.number(0.);
            let first = self.value(Op::GetElem, &[waits, zero]);
            self.await_value(first);
            let done = self.jump(Op::Jump, &[]);
            self.here(many);
            let all = self.call_core(b"\0awaitAll", &[waits]);
            self.await_value(all);
            self.here(done);
            // A component that failed while this module waited caches its
            // error here too, and this body does not run (ECMA-262
            // §16.2.1.5.3.4 GatherAvailableAncestors).
            let state = self.value(Op::LoadGlobal, &[slots.component.state]);
            let failed = self.number(2.);
            let failed = self.value(Op::StrictEq, &[state, failed]);
            let ok = self.jump(Op::JumpIfFalse, &[failed]);
            let error = self.value(Op::LoadGlobal, &[slots.component.completion]);
            self.emit(Op::Throw, &[error]);
            self.here(ok);
            self.here(none);
        }
        self.eval_statements(&part.body)?;
        self.module_return();
        if asynchronous {
            // An asynchronous body's abrupt completion fails its component
            // and caches the first error for every member, in a reaction job
            // as AsyncModuleExecutionRejected runs; a parent waiting on it
            // rejects through the same error.
            let error = self.reg();
            let end = self.pc();
            self.handler(start, end, error);
            let marker = self.component_failure(slots.component)?;
            let marker = self.make_closure(marker, &[]);
            if slots.awaits {
                // A body with top-level await rejects its capability, and
                // the rejection reaches the component in a later job.
                let settled = self.value(Op::NewPromise, &[]);
                self.emit(Op::ResolvePromise, &[settled, error]);
                self.value(Op::PromiseThen, &[settled, marker]);
            } else {
                // A body that waited only on dependencies runs inside the
                // job that fulfilled the last of them, and its failure is
                // recorded at once.
                let window = self.regs(2);
                self.emit(Op::LoadUndef, &[window]);
                self.emit(Op::Move, &[window + 1, error]);
                self.value(Op::Call, &[marker, window, 2]);
            }
            self.emit(Op::Throw, &[error]);
        }
        Ok(self.finish()?.0)
    }

    /// A function of one error that fails `shared` with it unless the
    /// component already failed.
    fn component_failure(&mut self, shared: Component) -> Result<u32> {
        // A reaction calls it with its receiver in register 0.
        self.frames.push(Frame::new("", 2));
        let error = 1;
        let state = self.value(Op::LoadGlobal, &[shared.state]);
        let failed = self.number(2.);
        let failed = self.value(Op::StrictEq, &[state, failed]);
        let cached = self.jump(Op::JumpIfTrue, &[failed]);
        let two = self.number(2.);
        self.emit(Op::StoreGlobal, &[shared.state, two]);
        self.emit(Op::StoreGlobal, &[shared.completion, error]);
        self.here(cached);
        self.module_return();
        Ok(self.finish()?.0)
    }

    /// ECMA-262 §16.2.1.5.3 Evaluate over a component: a failed component
    /// throws its cached error from every member; a complete one answers
    /// the completion of the member that entered it; a member already
    /// evaluating answers its own completion. A member's success is
    /// published only when the last evaluating member of its component
    /// returns.
    fn module_evaluator(
        &mut self,
        body: u32,
        slots: ModuleSlots,
        deps: &[ModuleSlots],
    ) -> Result<u32> {
        let shared = slots.component;
        self.frames.push(Frame::new("", 0));
        let state = self.value(Op::LoadGlobal, &[shared.state]);
        let open = self.jump(Op::JumpIfFalse, &[state]);
        let result = self.value(Op::LoadGlobal, &[shared.completion]);
        let failed = self.value(Op::LoadInt, &[2]);
        let failed = self.value(Op::StrictEq, &[state, failed]);
        let ok = self.jump(Op::JumpIfFalse, &[failed]);
        self.emit(Op::Throw, &[result]);
        self.here(ok);
        // A completed component whose promise has already fulfilled is no
        // longer asynchronous to a later importer.
        let result = if slots.asynchronous {
            self.call_core(b"\0settledModule", &[result])
        } else {
            result
        };
        self.emit(Op::Return, &[result]);
        self.here(open);
        let started = self.value(Op::LoadGlobal, &[slots.state]);
        let fresh = self.jump(Op::JumpIfFalse, &[started]);
        let own = self.value(Op::LoadGlobal, &[slots.completion]);
        self.emit(Op::Return, &[own]);
        self.here(fresh);
        let one = self.value(Op::LoadInt, &[1]);
        self.emit(Op::StoreGlobal, &[slots.state, one]);
        let depth = self.value(Op::LoadGlobal, &[shared.depth]);
        let deeper = self.value(Op::Add, &[depth, one]);
        self.emit(Op::StoreGlobal, &[shared.depth, deeper]);
        let start = self.pc();
        // ECMA-262 §16.2.1.5.3.1: dependencies are evaluated before the
        // body, synchronously, so an abrupt completion among them ends this
        // evaluation at once. One still pending (a promise) is waited for;
        // an ancestor in progress answers undefined and is not.
        let waits = self.value(Op::NewArray, &[]);
        for dep in deps {
            let result = self.evaluate_module(*dep);
            if dep.asynchronous {
                let settled = self.jump(Op::JumpIfFalse, &[result]);
                self.emit(Op::ArrayPush, &[waits, result]);
                self.here(settled);
            }
        }
        let code = self.make_closure(body, &[]);
        let mut result = self.value(Op::Call, &[code, waits, 1]);
        if slots.asynchronous && !slots.awaits {
            // A module that waits only on its dependencies is asynchronous
            // only while one of them is pending.
            result = self.call_core(b"\0settledModule", &[result]);
        }
        self.emit(Op::StoreGlobal, &[slots.completion, result]);
        let depth = self.value(Op::LoadGlobal, &[shared.depth]);
        let one = self.value(Op::LoadInt, &[1]);
        let shallower = self.value(Op::Sub, &[depth, one]);
        self.emit(Op::StoreGlobal, &[shared.depth, shallower]);
        let inner = self.jump(Op::JumpIfTrue, &[shallower]);
        self.emit(Op::StoreGlobal, &[shared.state, one]);
        self.emit(Op::StoreGlobal, &[shared.completion, result]);
        self.here(inner);
        self.emit(Op::Return, &[result]);
        let error = self.reg();
        let end = self.pc();
        self.handler(start, end, error);
        let failed = self.value(Op::LoadInt, &[2]);
        self.emit(Op::StoreGlobal, &[shared.state, failed]);
        self.emit(Op::StoreGlobal, &[shared.completion, error]);
        self.emit(Op::Throw, &[error]);
        Ok(self.finish()?.0)
    }

    fn failure_error(&mut self, error: &exact_js_syntax::Diagnostic) -> Reg {
        let kind = if error.code == "s2.import-attributes" {
            "TypeError"
        } else {
            "SyntaxError"
        };
        self.error(kind, &error.message)
    }

    fn importer(
        &mut self,
        slots: &ModuleSlots,
        namespace: Id,
        failure: Option<&exact_js_syntax::Diagnostic>,
    ) -> Result<u32> {
        self.frames.push(Frame::new("", 0));
        if slots.asynchronous {
            self.call_core(b"\0asyncStart", &[]);
        }
        if let Some(error) = failure {
            let value = self.failure_error(error);
            self.emit(Op::Throw, &[value]);
            return Ok(self.finish()?.0);
        }
        let completion = self.evaluate_module(*slots);
        if slots.asynchronous {
            self.await_value(completion);
        }
        let namespace = self.raw_read(namespace);
        self.emit(Op::Return, &[namespace]);
        Ok(self.finish()?.0)
    }

    pub(super) fn dynamic_import(
        &mut self,
        root: Id,
        request: usize,
        options: Option<&'a Expr>,
        span: Span,
    ) -> Result<Reg> {
        let Some(options) = options else {
            return self.queue_import(root, request, span);
        };
        let options = self.expr(options)?;
        let answer = self.reg();
        let start = self.pc();
        self.emit(Op::CheckImportOptions, &[options]);
        let end = self.pc();
        let result = self.queue_import(root, request, span)?;
        self.emit(Op::Move, &[answer, result]);
        let done = self.jump(Op::Jump, &[]);
        let error = self.reg();
        self.handler(start, end, error);
        let rejected = self.value(Op::NewPromise, &[]);
        self.emit(Op::RejectPromise, &[rejected, error]);
        self.emit(Op::Move, &[answer, rejected]);
        self.here(done);
        Ok(answer)
    }

    fn queue_import(&mut self, root: Id, request: usize, span: Span) -> Result<Reg> {
        let Some(graph) = &self.graph else {
            return self.err(
                span,
                "Compile literal imports with the bundled module graph",
            );
        };
        let target = graph
            .graph
            .parts
            .iter()
            .find(|part| part.root == root)
            .unwrap()
            .target(request);
        let loader = if let Some(target) = target {
            self.value(Op::LoadGlobal, &[graph.imports[&target]])
        } else {
            self.frames.push(Frame::new("", 0));
            let error = self.error("TypeError", "No bundled module for this specifier");
            self.emit(Op::Throw, &[error]);
            let (function, _) = self.finish()?;
            self.make_closure(function, &[])
        };
        let promise = self.value(Op::NewPromise, &[]);
        let undefined = self.value(Op::LoadUndef, &[]);
        self.emit(Op::ResolvePromise, &[promise, undefined]);
        Ok(self.value(Op::PromiseThen, &[promise, loader]))
    }

    fn module_return(&mut self) {
        let value = self.value(Op::LoadUndef, &[]);
        self.emit(Op::Return, &[value]);
    }
}
