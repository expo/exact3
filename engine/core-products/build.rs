use std::{env, fs, path::PathBuf};

#[path = "tests/support/selection_cases.rs"]
mod selection_cases;

fn main() {
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    let hello_source = "../../apps/hello/app.contract";
    println!("cargo:rerun-if-changed={hello_source}");
    let plan = contract::compile(include_str!("../../apps/hello/app.contract")).unwrap();
    fs::write(output.join("hello.plan"), plan.encode()).unwrap();
    fs::write(
        output.join("hello.links.rs"),
        exact_core_link::emit(&plan).unwrap(),
    )
    .unwrap();
    for (name, source) in [
        (
            "opacity-only",
            "../core-engine/tests/fixtures/opacity-only.contract",
        ),
        ("colour", "../core-link/tests/fixtures/colour.contract"),
        ("list", "fixtures/list-product.contract"),
        (
            "display-fill",
            "../core-plan/tests/fixtures/display-length-fill.contract",
        ),
        (
            "display-nested",
            "../core-plan/tests/fixtures/display-length-nested.contract",
        ),
        ("route", "fixtures/route-product.contract"),
    ] {
        println!("cargo:rerun-if-changed={source}");
        let plan = contract::compile(&fs::read_to_string(source).unwrap())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let links = exact_core_link::emit(&plan).unwrap_or_else(|e| panic!("{name}: {e}"));
        fs::write(output.join(format!("{name}.plan")), plan.encode()).unwrap();
        fs::write(output.join(format!("{name}.links.rs")), links).unwrap();
    }
    for &(name, source, fragment, replacement) in selection_cases::CASES {
        let without = source.replace(fragment, replacement);
        for (variant, source) in [("with", source), ("without", without.as_str())] {
            let mut plan = if name == "theme" && variant == "with" {
                let folder = output.join("selection-theme");
                fs::create_dir_all(&folder).unwrap();
                fs::write(folder.join("app.contract"), source).unwrap();
                fs::write(
                    folder.join("app.forma"),
                    "forma themed\n\ntheme\n  ink = #123456 scheme=fixed\n",
                )
                .unwrap();
                contract::compile_path(&folder.join("app.contract"))
            } else {
                contract::compile(source)
            }
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
            if name == "display-length" {
                let mut builder = exact_plan::builder::PlanBuilder::from_plan(plan);
                builder.theme_entry("flex", "", "#123456");
                plan = builder.finish().unwrap();
            }
            if name == "metric" {
                if variant == "with" {
                    let at = plan
                        .strings
                        .iter()
                        .position(|word| word == "0.875em")
                        .unwrap();
                    plan.strings.set(at, "-exact-grouped-card-inset");
                }
                for binding in plan.bindings.to_mut().iter_mut() {
                    if binding.id == exact_schema::StyleId::MarginLeft as u16
                        && binding.kind == exact_plan::BindingKind::Style
                    {
                        binding.written = false;
                    }
                }
            }
            if name == "offset-basis" {
                // A sibling's token resolves to the relative child's literal inset.
                let mut builder = exact_plan::builder::PlanBuilder::from_plan(plan);
                builder.theme_token("25%", "", "50%", 1, &[]);
                plan = builder.finish().unwrap();
            }
            let links = exact_core_link::emit(&plan).unwrap_or_else(|e| panic!("{name}: {e}"));
            fs::write(output.join(format!("{name}.{variant}.rs")), links).unwrap();
            if variant == "with" {
                fs::write(output.join(format!("{name}.plan")), plan.encode()).unwrap();
            }
        }
    }
}
