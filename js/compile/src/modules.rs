//! A bundled graph shares one bytecode artifact. The realm's global slots
//! hold the bindings, namespace objects and evaluation state of its modules.
use super::*;
use exact_js_syntax::modules::{Graph, Part};

pub(super) struct GraphSlots<'a> {
    graph: &'a Graph,
    imports: BTreeMap<usize, u32>,
    harness: BTreeMap<&'a str, Id>,
}

#[derive(Clone, Copy)]
struct ModuleSlots {
    evaluate: u32,
    state: u32,
    completion: u32,
    asynchronous: bool,
}

impl GraphSlots<'_> {
    pub(super) fn prelude_binding(&self, name: &str) -> Option<Id> {
        self.harness.get(name).copied()
    }
}

pub fn compile_graph(graph: &Graph, direct_exports: &[&str]) -> Result<BytecodeArtifact> {
    exact_js_syntax::nesting::on_large_stack(|| {
        Compiler::new(&graph.program).graph(graph, direct_exports)
    })
}

impl<'a> Compiler<'a> {
    fn graph(mut self, graph: &'a Graph, direct_exports: &[&str]) -> Result<BytecodeArtifact> {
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
        let mut parts: Vec<_> = graph
            .parts
            .iter()
            .map(|part| ModuleSlots {
                evaluate: self.module_slot(),
                state: self.module_slot(),
                completion: self.module_slot(),
                asynchronous: part.asynchronous,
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
        self.graph = Some(GraphSlots {
            graph,
            imports: imports.clone(),
            harness,
        });
        let mut actions = vec![self.instantiate_graph(graph, &parts, &imports)?];
        if let Some(prelude) = graph.prelude {
            actions.push(self.evaluate_root(parts[prelude])?);
        }
        actions.push(self.evaluate_root(parts[0])?);
        let cached = parts[0].asynchronous.then(|| self.module_slot());
        let init = self.initializer(&actions, cached)?;
        self.exports(init, direct_exports, cached.is_some())?;
        Ok(self.p)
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
    ) -> Result<u32> {
        self.frames.push(Frame::new("", 0));
        for part in &graph.parts {
            if part.failure.is_some() {
                continue;
            }
            let base = self.frame().next;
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
        for (part, slots) in graph.parts.iter().zip(parts) {
            let base = self.frame().next;
            let body = self.module_body(part, parts, slots.asynchronous)?;
            let evaluate = self.module_evaluator(body, *slots)?;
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
            let importer = self.importer(&parts[namespace.target], namespace.binding)?;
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

    fn module_body(
        &mut self,
        part: &'a Part,
        parts: &[ModuleSlots],
        asynchronous: bool,
    ) -> Result<u32> {
        self.frames.push(Frame::new("", 0));
        if asynchronous {
            self.frame().asynchronous = true;
            self.call_core(b"\0asyncStart", &[]);
        }
        if let Some(error) = &part.failure {
            let kind = if error.code == "s2.import-attributes" {
                "TypeError"
            } else {
                "SyntaxError"
            };
            let value = self.error(kind, &error.message);
            self.emit(Op::Throw, &[value]);
            return Ok(self.finish()?.0);
        }
        self.prepare(part.root);
        let mut waits = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for target in part.dependencies().filter(|id| seen.insert(*id)) {
            let target = parts[target];
            let result = self.evaluate_module(target);
            if target.asynchronous {
                waits.push(result);
            }
        }
        for result in waits {
            // An in-progress ancestor that has not suspended yet returns
            // undefined. A back-edge does not wait on that ancestor.
            let skip = self.jump(Op::JumpIfFalse, &[result]);
            self.await_value(result);
            self.here(skip);
        }
        self.eval_statements(&part.body)?;
        self.module_return();
        Ok(self.finish()?.0)
    }

    fn module_evaluator(&mut self, body: u32, slots: ModuleSlots) -> Result<u32> {
        self.frames.push(Frame::new("", 0));
        let state = self.value(Op::LoadGlobal, &[slots.state]);
        let fresh = self.jump(Op::JumpIfFalse, &[state]);
        let result = self.value(Op::LoadGlobal, &[slots.completion]);
        let failed = self.value(Op::LoadInt, &[2]);
        let failed = self.value(Op::StrictEq, &[state, failed]);
        let ok = self.jump(Op::JumpIfFalse, &[failed]);
        self.emit(Op::Throw, &[result]);
        self.here(ok);
        self.emit(Op::Return, &[result]);
        self.here(fresh);
        let started = self.value(Op::LoadInt, &[1]);
        self.emit(Op::StoreGlobal, &[slots.state, started]);
        let start = self.pc();
        let code = self.make_closure(body, &[]);
        let result = self.value(Op::Call, &[code, 0, 0]);
        self.emit(Op::StoreGlobal, &[slots.completion, result]);
        self.emit(Op::Return, &[result]);
        let error = self.reg();
        let end = self.pc();
        self.handler(start, end, error);
        let failed = self.value(Op::LoadInt, &[2]);
        self.emit(Op::StoreGlobal, &[slots.state, failed]);
        self.emit(Op::StoreGlobal, &[slots.completion, error]);
        self.emit(Op::Throw, &[error]);
        Ok(self.finish()?.0)
    }

    fn importer(&mut self, slots: &ModuleSlots, namespace: Id) -> Result<u32> {
        self.frames.push(Frame::new("", 0));
        if slots.asynchronous {
            self.call_core(b"\0asyncStart", &[]);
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
