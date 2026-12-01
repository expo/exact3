//! The floor (`exact-js-floor`) as an engine under test, behind the same
//! realm interface: the same compiled and verified program as the Rust VM
//! runs, with the same host object and wrapper, so the two differ only in
//! the engine that runs it.
use crate::rust_vm::{verified_program, RustVm};
use crate::{Engine, Failure, Limits, Profile, Program, Refused};
use exact_js_floor::realm::{FloorProgram, FloorRealm};
use exact_js_vm_api::{JsRealm, Thrown};

pub struct Floor;

impl Engine for Floor {
    type Realm = FloorRealm;
    type Unit = FloorProgram;
    fn name(&self) -> &'static str {
        "floor"
    }
    fn profile(&self) -> Profile {
        RustVm.profile()
    }
    fn compile(&self, program: &Program<'_>) -> Result<FloorProgram, Refused> {
        let (artifact, proof) = verified_program(program)?;
        Ok(FloorProgram::verified(artifact, &proof))
    }
    fn instantiate(&self, unit: FloorProgram, limits: Limits) -> Result<FloorRealm, Failure> {
        let mut realm = FloorRealm::new(limits, Default::default());
        realm.load(unit)?;
        Ok(realm)
    }
    fn thrown(&self, thrown: &Thrown, realm: Option<&mut FloorRealm>) -> (Option<String>, String) {
        crate::rust_vm::thrown_parts(thrown, realm)
    }
}
