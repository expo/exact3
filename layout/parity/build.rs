//! Compile the kernel's generators with a different comparison function.
//! Only input constructors enter this test target. Their original tests and
//! cache-policy checks remain in the kernel integration target.
use quote::ToTokens;
use std::{collections::BTreeSet, env, fs, path::PathBuf};
use syn::{Item, Type};

fn main() {
    let source = "tests/fixtures/kernel_it/layout_equality.rs";
    println!("cargo:rerun-if-changed={source}");
    let mut required = BTreeSet::from([
        "Rng",
        "World",
        "impl Rng",
        "impl World",
        "WORDS",
        "random_style",
        "run_random",
        "run_panes_counted",
        "multicol_world",
        "run_multicol_counted",
    ]);
    let mut code = String::new();
    for item in syn::parse_file(&fs::read_to_string(source).unwrap())
        .unwrap()
        .items
    {
        let name = match &item {
            Item::Fn(f) => f.sig.ident.to_string(),
            Item::Const(c) => c.ident.to_string(),
            Item::Struct(s) => s.ident.to_string(),
            Item::Impl(i) => match i.self_ty.as_ref() {
                Type::Path(p) => format!("impl {}", p.path.to_token_stream()),
                _ => continue,
            },
            _ => continue,
        };
        if required.remove(name.as_str()) {
            code.push_str(&item.to_token_stream().to_string());
            code.push('\n');
        }
    }
    assert!(
        required.is_empty(),
        "missing kernel generator definitions {required:?}"
    );
    let code = code.replace("exact_kernel ::", "exact_style_api ::");
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("generators.rs"),
        code,
    )
    .unwrap();
}
