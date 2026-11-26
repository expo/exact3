//! Realm-local identities used by language operations and feature probes.
use super::*;
use exact_js_syntax::DYNAMIC_FUNCTIONS;
const ERRORS: [&str; 5] = [
    "Error",
    "EvalError",
    "ReferenceError",
    "TypeError",
    "RangeError",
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
        for name in std::mem::take(&mut self.dynamics) {
            let f = self.disabled_function()?;
            self.set(obj, &name, f);
        }
        if !self.errors.is_empty() {
            self.error_slot("Error");
            let empty = self.value(Op::LoadUndef, &[]);
            let mut base = self.value(Op::LoadNull, &[]);
            for name in ERRORS {
                if let Some(&slot) = self.errors.get(name) {
                    let class = self.value(Op::NewClass, &[empty, base]);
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
