#![cfg(target_os = "macos")]

use exact_apple_tool::build::{self, Options};
use std::fs;

fn compile_contract(name: &str, source: &str) -> exact_apple_tool::Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let app_dir = tmp.path().join(name);
    fs::create_dir_all(&app_dir).map_err(|e| e.to_string())?;
    let contract_path = app_dir.join("app.contract");
    fs::write(&contract_path, source).map_err(|e| e.to_string())?;
    build::compile_app_from(
        Options {
            simulator: true,
            development: false,
            reference: false,
        },
        name,
        &contract_path,
    )
}

#[test]
fn ios_box_shadow_only_compiles() {
    compile_contract(
        "box-shadow-only",
        r##"component App:
  view:
    column width=200 height=120 border-radius=12 background-color="#ffffff" box-shadow="0 2px 6px rgba(0, 0, 0, 0.2), 0 8px 20px rgba(0, 0, 0, 0.12), inset 0 1px 2px rgba(0, 0, 0, 0.1)":
      text "Shadow"
"##,
    )
    .expect("box-shadow-only iOS app must compile");
}

#[test]
fn ios_box_shadow_with_translate_compiles() {
    compile_contract(
        "box-shadow-and-translate",
        r##"component App:
  state offset = 12
  view:
    column width=200 height=120 border-radius=12 background-color="#ffffff" translate=`${offset}px 4px` box-shadow="0 2px 6px rgba(0, 0, 0, 0.2), 0 8px 20px rgba(0, 0, 0, 0.12), inset 0 1px 2px rgba(0, 0, 0, 0.1)":
      text "Shadow + Translate"
"##,
    )
    .expect("box-shadow + translate iOS app must compile");
}

#[test]
fn ios_translate_without_box_shadow_compiles() {
    compile_contract(
        "translate-only",
        r##"component App:
  state offset = 12
  view:
    column width=200 height=120 background-color="#ffffff" translate=`${offset}px 4px`:
      text "Translate"
"##,
    )
    .expect("translate-only iOS app must compile");
}

#[test]
fn ios_scale_without_translation_compiles() {
    compile_contract(
        "scale-only",
        r#"component App
  state zoom = 2
  view
    column scale=zoom width=80 height=40
      text "Scaled"
"#,
    )
    .unwrap();
}
