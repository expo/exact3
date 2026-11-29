//! Produces the size probes' programs and optional baked AOT safe-Rust modules.
use exact_js_compile::aot::{emit_rust, AotOptions, Selection};
use exact_js_vm_api::{
    bytecode::{BytecodeArtifact, Function, Op},
    BuiltinUnit,
};
use std::{env, fs, path::PathBuf};

/// Hot functions executed by a warm J4 call (14/824 functions, 100.00% of executed instructions).
const J4_HOT: &[u32] = &[
    440, 128, 26, 446, 308, 292, 527, 421, 424, 636, 389, 291, 823, 822,
];

/// Hot functions executed by a warm J5 call (43/1735 functions, 99.53% of executed instructions,
/// including generator function 1730).
const J5_HOT: &[u32] = &[
    1597, 663, 40, 1596, 1730, 1474, 1572, 1237, 683, 1524, 1573, 1557, 1558, 1556, 646, 89, 730,
    5, 1464, 1086, 753, 771, 773, 655, 752, 65, 650, 662, 869, 83, 63, 674, 1585, 684, 85, 64,
    1473, 645, 1463, 84, 751, 1729, 1571,
];

const SELFTEST_SRC: &str = r#"
function helper(x) { return x * 3 + 1; }
function deep(n) { return n <= 0 ? 0 : 1 + deep(n - 1); }
function makeCounter(start) {
    let v = start;
    return function(d) { v = v + d; return v; };
}
function* genSteps(n) {
    let acc = 0;
    for (let i = 1; i <= n; i++) {
        const add = yield acc;
        acc += add ?? i;
    }
    return acc;
}
class Box {
    constructor(a, b, c, d, e, f) {
        this.a = a; this.b = b; this.c = c;
        this.d = d; this.e = e; this.f = f;
    }
    sum() { return this.a + this.b + this.c + this.d + this.e + this.f + (this.missing ?? 0); }
}
export function main() {
    let total = 0;
    const ctr = makeCounter(10);
    for (let i = 0; i < 20; i++) {
        total += helper(i) + ctr(2);
    }
    const bx = new Box(1, 2, 3, 4, 5, 6);
    bx.f = 16;
    total += bx.sum();
    try {
        throw new Error("boom");
    } catch (e) {
        total += e.message.length;
    }
    total += deep(300);
    const g = genSteps(5);
    let r = g.next();
    while (!r.done) {
        total += r.value;
        r = g.next(3);
    }
    return total + r.value;
}
export function startGen() {
    globalThis.__g = genSteps(4);
    return globalThis.__g.next().value;
}
export function stepGen(v) {
    const r = globalThis.__g.next(v);
    return r.value;
}
"#;

const STUB_TEMPLATE: &str = r#"
use exact_js_vm::aot::CompiledModule;
pub static NAME: CompiledModule = CompiledModule {
    bytecode_digest: [0; 32],
    header_digest: [0; 32],
    func_count: 0,
    call_sites: 0,
    elem_sites: 0,
    set_elem_sites: 0,
    field_sites: 0,
    construct_sites: 0,
    has_sites: 0,
    instanceof_sites: 0,
    regsym_sites: 0,
    functions: &[],
};
"#;

fn main() {
    println!("cargo:rerun-if-env-changed=EXACT_JS_AOT_DIR");
    println!("cargo:rerun-if-env-changed=EXACT_JS_AOT_ALL");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for (name, typed) in [("number-core.bin", false), ("number-typed.bin", true)] {
        let mut entry = Function::new("main", if typed { 2 } else { 1 });
        entry.emit(Op::LoadInt, &[0, 42]);
        if typed {
            entry.emit(Op::NewArrayBuffer, &[1, 0]);
            entry.emit(Op::BufferByteLen, &[0, 1]);
        }
        entry.emit(Op::Return, &[0]);
        let mut artifact = BytecodeArtifact::new(vec![entry]);
        if typed {
            artifact.required_units |= BuiltinUnit::TypedArrays as u32;
        }
        fs::write(out.join(name), artifact.encode()).unwrap();
    }

    let optional = compile(
        r#"export function main() {
            const proxy = new Proxy({n: new ArrayBuffer(42).byteLength}, {});
            return /^\d+$/.test(String(proxy.n)) ? proxy.n : 0;
        }"#,
    );
    fs::write(out.join("number-optional.bin"), optional.encode()).unwrap();

    for (name, source) in [
        (
            "intl-probe.bin",
            "export function main() { return typeof globalThis.Intl; }",
        ),
        (
            "core-probe.bin",
            "export function main() { return typeof globalThis.Int1; }",
        ),
    ] {
        let artifact = compile(source);
        let mut bytes = artifact.required_units.to_le_bytes().to_vec();
        bytes.extend(artifact.encode());
        fs::write(out.join(name), bytes).unwrap();
    }

    // Generate AOT self-test module + its bytecode.
    let selftest_art = compile(SELFTEST_SRC);
    let selftest_wire = selftest_art.encode();
    fs::write(out.join("aot-selftest.bc"), &selftest_wire).unwrap();
    let selftest_rs = emit_rust(
        &selftest_wire,
        &AotOptions {
            selection: Selection::All,
            module_name: "AOT_SELFTEST",
            ..Default::default()
        },
    )
    .expect("aot selftest emit");
    fs::write(out.join("aot_selftest.rs"), selftest_rs.rust_source).unwrap();

    // Generate AOT modules for J4 and J5 if precompiled .exbc artifacts exist.
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let default_dir = manifest_dir
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("target/js-reading-main/input");
    let aot_dir = env::var_os("EXACT_JS_AOT_DIR")
        .map(PathBuf::from)
        .unwrap_or(default_dir);
    let translate_all = env::var_os("EXACT_JS_AOT_ALL").is_some();

    for (job, mod_name, hot_ids, file) in [
        ("j4", "AOT_J4", J4_HOT, "aot_j4.rs"),
        ("j5", "AOT_J5", J5_HOT, "aot_j5.rs"),
    ] {
        let path = aot_dir.join(format!("{job}.exbc"));
        println!("cargo:rerun-if-changed={}", path.display());
        if let Ok(raw) = fs::read(&path) {
            let wire = &raw[4..];
            let selection = if translate_all {
                Selection::All
            } else {
                Selection::Functions(hot_ids)
            };
            let generated = emit_rust(
                wire,
                &AotOptions {
                    selection,
                    module_name: mod_name,
                    ..Default::default()
                },
            )
            .unwrap_or_else(|e| panic!("aot emit {job}: {e}"));
            fs::write(out.join(file), generated.rust_source).unwrap();
        } else {
            fs::write(out.join(file), STUB_TEMPLATE.replace("NAME", mod_name)).unwrap();
        }
    }
}

fn compile(source: &str) -> BytecodeArtifact {
    let module = exact_js_syntax::parse(
        source,
        exact_js_syntax::Mode::Module,
        &exact_js_syntax::Options::default(),
    )
    .expect("probe source");
    exact_js_compile::compile_artifact(&module).expect("probe bytecode")
}
