//! Generated bodies at the limits verification is bounded on (LLP 1189).
use exact_js_vm_api::bytecode::{
    BytecodeArtifact, Function, HandlerRange, Op, SUSPEND_START, SUSPEND_YIELD,
};

/// A generator body of `registers` registers and `points` suspension points.
pub fn suspending(registers: u32, points: u32) -> Vec<u8> {
    let mut function = Function::new("run", registers);
    function.emit(Op::Suspend, &[0, 1, 2, 0, SUSPEND_START]);
    for index in 1..points {
        function.emit(Op::Suspend, &[0, 1, 2, index, SUSPEND_YIELD]);
    }
    function.emit(Op::Return, &[0]);
    BytecodeArtifact::new(vec![function]).encode()
}

/// A generator body whose liveness travels one instruction a pass: each of
/// `jumps` instructions jumps to the one before it, and each of `handlers`
/// ranges covers one of them.
pub fn chained(jumps: u32, handlers: u32) -> Vec<u8> {
    let mut function = Function::new("run", 8);
    function.emit(Op::Suspend, &[0, 1, 2, 0, SUSPEND_START]);
    let mut before = function.emit(Op::Return, &[3]);
    for k in 0..jumps {
        let at = function.emit_wide(Op::Jump, &[before]);
        if k < handlers {
            function.handlers.push(HandlerRange {
                start: before,
                end: at,
                handler_pc: 0,
                catch_reg: 4,
            });
        }
        before = at;
    }
    BytecodeArtifact::new(vec![function]).encode()
}
