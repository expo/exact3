//! Realm-local identities used by language operations and feature probes.
use super::*;
use exact_js_syntax::DYNAMIC_FUNCTIONS;
const CORE: &[&str] = &[
    "Object",
    "Function",
    "Array",
    "String",
    "Number",
    "Boolean",
    "Math",
    "JSON",
    "Map",
    "Set",
    "WeakMap",
    "WeakSet",
    "Promise",
    "Symbol",
    "isNaN",
    "isFinite",
    "parseInt",
    "parseFloat",
    "queueMicrotask",
];
const TYPED: &[&str] = &[
    "ArrayBuffer",
    "DataView",
    "Int8Array",
    "Uint8Array",
    "Int16Array",
    "Uint16Array",
    "Int32Array",
    "Uint32Array",
    "Float32Array",
    "Float64Array",
];
const ERRORS: [&str; 7] = [
    "Error",
    "EvalError",
    "ReferenceError",
    "TypeError",
    "RangeError",
    "SyntaxError",
    "AggregateError",
];
impl Compiler<'_> {
    pub(super) fn error_slot(&mut self, name: &str) -> u32 {
        if let Some(&g) = self.errors.get(name) {
            return g;
        }
        let slot = self.p.globals;
        self.p.globals += 1;
        self.errors.insert(name.to_owned(), slot);
        slot
    }
    pub(super) fn error(&mut self, name: &str, message: &str) -> Reg {
        let slot = self.error_slot(name);
        let cls = self.value(Op::LoadGlobal, &[slot]);
        let obj = self.value(Op::NewInstance, &[cls]);
        let msg = self.text(message.as_bytes());
        self.set(obj, "message", msg);
        obj
    }
    fn disabled_function(&mut self) -> Result<Reg> {
        let idx = if let Some(i) = self.eval {
            i
        } else {
            self.frames.push(Frame::new("", 0));
            let err = self.error("EvalError", "Dynamic code generation is disabled");
            self.emit(Op::Throw, &[err]);
            let (i, _) = self.finish()?;
            self.eval = Some(i);
            i
        };
        Ok(self.make_closure(idx, &[]))
    }
    pub(super) fn global(&mut self, name: &str, allow_missing: bool) -> Reg {
        match name {
            "undefined" => self.value(Op::LoadUndef, &[]),
            "NaN" => self.number(f64::NAN),
            "Infinity" => self.number(f64::INFINITY),
            "globalThis" => {
                self.expose_globals = true;
                self.value(Op::LoadGlobal, &[GLOBAL_OBJECT])
            }
            n if CORE.contains(&n) || TYPED.contains(&n) => {
                self.core_globals.insert(n.to_owned());
                let obj = self.value(Op::LoadGlobal, &[GLOBAL_OBJECT]);
                self.get(obj, n)
            }
            n if ERRORS.contains(&n) => {
                let g = self.error_slot(n);
                self.value(Op::LoadGlobal, &[g])
            }
            n if DYNAMIC_FUNCTIONS.contains(&n) => {
                self.dynamics.insert(n.to_owned());
                let obj = self.value(Op::LoadGlobal, &[GLOBAL_OBJECT]);
                self.get(obj, n)
            }
            _ => {
                let obj = self.value(Op::LoadGlobal, &[GLOBAL_OBJECT]);
                if allow_missing {
                    return self.get(obj, name);
                }
                let key = self.text(name.as_bytes());
                let exists = self.value(Op::HasProperty, &[key, obj]);
                let found = self.jump(Op::JumpIfTrue, &[exists]);
                let e = self.error("ReferenceError", &format!("{name} is not defined"));
                self.emit(Op::Throw, &[e]);
                self.here(found);
                self.get(obj, name)
            }
        }
    }
    pub(super) fn install_intrinsics(&mut self) -> Result<()> {
        let obj = self.value(Op::LoadGlobal, &[GLOBAL_OBJECT]);
        if self.expose_globals {
            self.set(obj, "globalThis", obj);
            self.dynamics.extend(DYNAMIC_FUNCTIONS.map(str::to_owned));
            for name in ERRORS {
                self.error_slot(name);
            }
        }
        if self.expose_globals {
            self.core_globals.extend(CORE.iter().map(|n| n.to_string()));
            if self.p.required_units & exact_js_vm_api::BuiltinUnit::TypedArrays as u32 != 0 {
                self.core_globals
                    .extend(TYPED.iter().map(|s| s.to_string()))
            }
        }
        self.dynamics.remove("Function");
        for name in std::mem::take(&mut self.core_globals) {
            if name == "Function" {
                self.error_slot("EvalError");
            }
            let key = self.string(name.as_bytes());
            let v = self.value(
                if TYPED.contains(&name.as_str()) {
                    Op::TypedGlobal
                } else {
                    Op::CoreGlobal
                },
                &[key],
            );
            self.set(obj, &name, v)
        }
        for name in std::mem::take(&mut self.dynamics) {
            let f = self.disabled_function()?;
            self.set(obj, &name, f);
        }
        if !self.errors.is_empty() {
            self.error_slot("Error");
            let mut base = self.value(Op::LoadNull, &[]);
            for name in ERRORS {
                if let Some(&slot) = self.errors.get(name) {
                    let key = self.string(name.as_bytes());
                    let ctor = self.value(Op::ErrorConstructor, &[key]);
                    let class = self.value(Op::NewClass, &[ctor, base]);
                    self.emit(Op::StoreGlobal, &[slot, class]);
                    self.set(obj, name, class);
                    let proto = self.get(class, "prototype");
                    let n = self.text(name.as_bytes());
                    self.set(proto, "name", n);
                    if name == "Error" {
                        base = class
                    }
                }
            }
        }
        Ok(())
    }
}
