#![forbid(unsafe_code)]

use exact_js_vm_api::{bytecode::*, BuiltinUnit};

/// Every register holds its own closure until return. Keep the first slot
/// on every page in a global, in both the 96- and 128-byte classes.
pub fn sparse(pages: u32) -> BytecodeArtifact {
    use Op::*;
    let mut functions = vec![];
    for (class, captures) in [(96, 11), (128, 15)] {
        let per_page = 16384 / class;
        let mut f = Function::new(&format!("fill{class}"), pages * per_page + 16);
        for i in 0..pages * per_page {
            f.emit(
                NewClosure,
                &[16 + i, if class == 96 { 2 } else { 3 }, 0, captures],
            );
            if i % per_page == 0 {
                f.emit(
                    StoreGlobal,
                    &[
                        5 + i / per_page + if class == 96 { 0 } else { pages },
                        16 + i,
                    ],
                );
            }
        }
        f.emit(Return, &[0]);
        functions.push(f);
    }
    for n in [11, 15] {
        let mut f = Function::new("", 1);
        f.upvalues = n;
        f.emit(Return, &[0]);
        functions.push(f)
    }
    let mut allocate = Function::new("buffer", 2);
    allocate.emit(NewArrayBuffer, &[1, 0]);
    allocate.emit(Return, &[0]);
    functions.push(allocate);
    let mut clear = Function::new("clear", 1);
    for g in 5..5 + pages * 2 {
        clear.emit(StoreGlobal, &[g, 0]);
    }
    clear.emit(Return, &[0]);
    functions.push(clear);
    let mut p = BytecodeArtifact::new(functions);
    p.globals = 5 + pages * 2;
    p.required_units |= BuiltinUnit::TypedArrays as u32;
    p
}
