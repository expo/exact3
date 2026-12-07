use std::{env, fs, path::PathBuf};

#[path = "tests/support/selection_cases.rs"]
mod selection_cases;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(exact_sdui)");
    let source = "../../apps/hello/app.contract";
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    println!("cargo:rerun-if-changed={source}");
    let plan = contract::compile(include_str!("../../apps/hello/app.contract")).unwrap();
    fs::write(output.join("hello.plan"), plan.encode()).unwrap();
    fs::write(
        output.join("hello.links.rs"),
        exact_core_link::emit(&plan).unwrap(),
    )
    .unwrap();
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
                    if binding.id == exact_kernel::StyleId::MarginLeft as u16
                        && binding.kind == exact_plan::BindingKind::Style
                    {
                        binding.written = false;
                    }
                }
            }
            let links = exact_core_link::emit(&plan).unwrap_or_else(|e| panic!("{name}: {e}"));
            fs::write(output.join(format!("{name}.{variant}.rs")), links).unwrap();
            if variant == "with" {
                fs::write(output.join(format!("{name}.plan")), plan.encode()).unwrap();
            }
        }
    }
    fs::write(output.join("sides_visit.rs"), sides_visit()).unwrap();
}

fn sides_visit() -> String {
    let catalogue = "../../scene/tables/scene.json";
    println!("cargo:rerun-if-changed={catalogue}");
    let table: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(catalogue).unwrap()).unwrap();
    let (mut fields, mut visits) = (String::new(), String::new());
    for t in table["tables"].as_array().unwrap() {
        let (Some(rows), Some(name)) = (t["rows"].as_str(), t["name"].as_str()) else {
            continue;
        };
        if rows == "nodes" {
            continue;
        }
        let cfg = match t["feature"].as_str() {
            None => String::new(),
            Some("images") => "#[cfg(exact_canvas_images)] ".into(),
            Some("native") => "#[cfg(exact_native)] ".into(),
            Some("admission") => "#[cfg(exact_scene_admission)] ".into(),
            Some("vectors") => "#[cfg(exact_vectors)] ".into(),
            Some("sdui") => "#[cfg(any(not(target_os = \"android\"), exact_sdui))] ".into(),
            Some("tier2_text") => "#[cfg(exact_tier2_text)] ".into(),
            Some(other) => panic!("map the scene feature {other} to its selection"),
        };
        fields += &format!("{cfg}{rows},\n");
        visits += &format!("{cfg}add::<exact_scene::{name}>(scene, identities, {rows});\n");
    }
    let destructure = format!("let exact_scene::Sides {{\n{fields}}} = sides;\n");
    format!("{{\n{destructure}{visits}}}\n")
}
