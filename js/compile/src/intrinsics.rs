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
    "Iterator",
    "isNaN",
    "isFinite",
    "parseInt",
    "parseFloat",
    "queueMicrotask",
    "encodeURI",
    "encodeURIComponent",
    "decodeURI",
    "decodeURIComponent",
];
const TYPED: &[&str] = &[
    "ArrayBuffer",
    "SharedArrayBuffer",
    "DataView",
    "Int8Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "Int16Array",
    "Uint16Array",
    "Int32Array",
    "Uint32Array",
    "Float32Array",
    "Float16Array",
    "Float64Array",
];
const ERRORS: [&str; 8] = [
    "Error",
    "EvalError",
    "ReferenceError",
    "TypeError",
    "RangeError",
    "SyntaxError",
    "AggregateError",
    "URIError",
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
    fn disabled_function(&mut self, name: &str) -> Result<Reg> {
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
        let closure = self.make_closure(idx, &[]);
        if name != "eval" {
            return Ok(closure);
        }
        let name = self.text(b"eval");
        let length = self.number(1.);
        let source = self.text(b"function eval() { [native code] }");
        let constructable = self.value(Op::LoadBool, &[0]);
        Ok(self.call_core(
            b"\0function",
            &[closure, name, length, source, constructable],
        ))
    }
    pub(super) fn global(&mut self, name: &str, allow_missing: bool) -> Reg {
        if let Some(binding) = self.graph.as_ref().and_then(|g| g.prelude_binding(name)) {
            return self.read(binding);
        }
        match name {
            "undefined" => self.value(Op::LoadUndef, &[]),
            "NaN" => self.number(f64::NAN),
            "Infinity" => self.number(f64::INFINITY),
            "globalThis" => {
                self.expose_globals = true;
                self.value(Op::LoadGlobal, &[GLOBAL_OBJECT])
            }
            "RegExp" => {
                self.core_globals.insert(name.to_owned());
                let object = self.value(Op::LoadGlobal, &[GLOBAL_OBJECT]);
                self.get(object, name)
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
            self.define_global(obj, "globalThis", obj);
            // §19.1: the value properties are neither writable, enumerable
            // nor configurable.
            for (name, value) in [
                ("undefined", None),
                ("NaN", Some(f64::NAN)),
                ("Infinity", Some(f64::INFINITY)),
            ] {
                let value = match value {
                    Some(n) => self.number(n),
                    None => self.value(Op::LoadUndef, &[]),
                };
                let key = self.text(name.as_bytes());
                let flags = self.value(Op::LoadInt, &[0]);
                self.call_core(b"\0defineGlobal", &[obj, key, value, flags]);
            }
            self.dynamics.extend(DYNAMIC_FUNCTIONS.map(str::to_owned));
            for name in ERRORS {
                self.error_slot(name);
            }
        }
        if self.expose_globals {
            self.core_globals.extend(CORE.iter().map(|n| n.to_string()));
            if self.p.required_units & exact_js_vm_api::BuiltinUnit::RegExp as u32 != 0 {
                self.core_globals.insert("RegExp".to_owned());
            }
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
            if name == "RegExp" {
                let value = self.value(Op::RegExpGlobal, &[]);
                self.define_global(obj, &name, value);
                continue;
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
            self.define_global(obj, &name, v)
        }
        for name in std::mem::take(&mut self.dynamics) {
            let f = self.disabled_function(&name)?;
            self.define_global(obj, &name, f);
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
                    self.define_global(obj, name, class);
                    if name == "Error" {
                        base = class
                    }
                }
            }
        }
        Ok(())
    }
    /// A global built-in is writable and configurable but not enumerable (§19).
    fn define_global(&mut self, obj: Reg, name: &str, value: Reg) {
        let key = self.text(name.as_bytes());
        let flags = self.value(Op::LoadInt, &[5]);
        self.call_core(b"\0defineGlobal", &[obj, key, value, flags]);
    }
}
