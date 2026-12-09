#[path = "../navigation_forms/observer.rs"]
mod observer;

use exact_apple_tool::{
    build::{self, Options},
    root,
    simulator::Simulator,
    Result,
};
use std::fs;

#[test]
#[ignore = "reads the routed and plain iOS automation trees through XCTest"]
fn tagged_buttons_have_one_native_scroll_path() -> Result<()> {
    super::hourly::catalogue(true)?;
    let out = root().join("target/accessibility-duplicate");
    let mut products = Vec::new();
    for (kind, body) in [
        ("routed", include_str!("duplicate-screen.contract")),
        ("plain", include_str!("duplicate-plain.contract")),
        ("painted", include_str!("duplicate-painted.contract")),
        ("barred", include_str!("duplicate-painted.contract")),
    ] {
        let name = format!("accessibility-duplicate-{kind}");
        let source = out.join(&name);
        fs::create_dir_all(&source).map_err(|error| error.to_string())?;
        fs::write(
            source.join("app.json"),
            fs::read_to_string(root().join("apps/hello/app.json"))
                .unwrap()
                .replace("  \"contractEdition\": \"slate-1\",\n", ""),
        )
        .map_err(|error| error.to_string())?;
        let contract = source.join("app.contract");
        // The barred product is the painted screen with its navigation bar shown.
        let body = if kind == "barred" {
            body.replace(" navigationBar=\"none\"", "")
        } else {
            body.to_owned()
        };
        fs::write(&contract, format!("fn stripCount(): number = 3\n{body}"))
            .map_err(|error| error.to_string())?;
        if kind == "painted" {
            products.push(build::build_scroll_only_automation_seed(
                "accessibility-duplicate-painted-seed",
                &contract,
            )?);
        }
        for development in [true, false] {
            products.push(build::build_app_from(
                Options {
                    simulator: true,
                    development,
                    reference: false,
                },
                &name,
                &contract,
            )?);
        }
    }
    let mut device = Simulator::named(&format!("accessibility-duplicate-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        for product in &products {
            observer::install(&device.id, &product.bundle)?;
        }
        observer::observe(
            &device.id,
            &out.join(std::process::id().to_string()),
            include_str!("DuplicateSnapshot.swift"),
            "AX ",
        )?;
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}
