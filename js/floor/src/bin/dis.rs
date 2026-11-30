//! Prints a module's functions as decoded instructions.
use exact_js_floor::decode::decode;
use exact_js_syntax::Mode;
use exact_js_vm_api::bytecode::Constant;

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let only = std::env::args().nth(2);
    let src = std::fs::read_to_string(path).unwrap();
    let m = exact_js_syntax::parse(&src, Mode::Module, &Default::default()).unwrap();
    let a = exact_js_compile::compile_artifact(&m).unwrap();
    println!(
        "globals {} constants {} shapes {} functions {}",
        a.globals,
        a.constants.len(),
        a.shapes.len(),
        a.functions.len()
    );
    if only.is_none() {
        for (i, c) in a.constants.iter().enumerate() {
            match c {
                Constant::Number(n) => println!("k{i} = {n}"),
                Constant::String(s) => println!("k{i} = {:?}", String::from_utf8_lossy(s)),
            }
        }
        for (i, s) in a.shapes.iter().enumerate() {
            println!("shape{i} = {s:?}");
        }
    }
    for (i, f) in a.functions.iter().enumerate() {
        if only
            .as_ref()
            .is_some_and(|o| *o != f.name && *o != i.to_string())
        {
            continue;
        }
        println!(
            "fn {i} {:?} regs {} upvalues {} sites {} handlers {:?}",
            f.name, f.reg_count, f.upvalues, f.sites, f.handlers
        );
        for inst in decode(f) {
            let n = inst.op.operands().len();
            println!("  {:5} {:?} {:?}", inst.at, inst.op, &inst.args[..n]);
        }
    }
}
