#![forbid(unsafe_code)]
mod support;
use exact_js_vm::Realm;
// EXJS main: LoadInt, NewArrayBuffer, BufferByteLen, Return.
const BYTECODE: &[u8] = &[
    69, 88, 74, 83, 1, 0, 0, 0, 2, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0,
    0, 0, 1, 0, 0, 0, 4, 0, 0, 0, 109, 97, 105, 110, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 11, 0, 0, 0, 1, 0, 42, 58, 1, 0, 62, 0, 1, 29, 0,
];
fn main() {
    support::run(
        Realm::with_builtins(
            Default::default(),
            Default::default(),
            &exact_js_typed_arrays::TypedArrays,
        ),
        BYTECODE,
    )
}
