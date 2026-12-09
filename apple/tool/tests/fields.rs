//! Field hints are compared with independently configured UIKit controls.
#[path = "fields/completed.rs"]
mod completed;
#[path = "hourly/mod.rs"]
mod hourly;
#[path = "fields/xctest.rs"]
mod xctest;
use exact_apple_tool::{
    build::{self, Options},
    root,
    simulator::Simulator,
    Result,
};
use std::fs;
use xctest::run_field_xctest;
#[test]
fn field_fixture_compiles_and_selects_hints() {
    let plan = contract::compile_path(&root().join("apps/apple-fields/app.contract")).unwrap();
    assert!(exact_apple_tool::selection::native_hints(&plan));
    for app in ["hello", "notes"] {
        let plan =
            contract::compile_path(&root().join(format!("apps/{app}/app.contract"))).unwrap();
        assert!(!exact_apple_tool::selection::native_hints(&plan), "{app}");
    }
}
#[test]
#[ignore = "presents fields and independent UIKit controls on an owned simulator"]
fn fields_match_uikit_and_refuse_trait_mutations() -> Result<()> {
    hourly::catalogue(true)?;
    let product = build::build_app(
        Options {
            simulator: true,
            development: true,
            reference: false,
        },
        "apple-fields",
    )?;
    let mut device = Simulator::named(&format!("native-fields-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        device.install(&product)?;
        for seed in [
            "control",
            "field-placeholder",
            "field-placeholder-colour",
            "field-capitalization",
            "field-content",
            "field-correction",
            "field-return",
            "field-keyboard",
        ] {
            let report = device.documents(&product)?.join("fields.json");
            let _ = fs::remove_file(&report);
            let pid = device.start(&product, &["--fields-suite", "--applier-seed", seed])?;
            let row = device.tree(&product, "fields.json", pid);
            device.stop(pid)?;
            let row = row?;
            let failures = row["failures"].as_array().ok_or("missing failures")?;
            if seed == "control" {
                assert!(failures.is_empty(), "{row}");
            } else {
                assert!(!failures.is_empty(), "native seed {seed} escaped: {row}");
            }
            eprintln!(
                "{seed}: {} comparisons; {} refusals",
                row["comparisons"],
                failures.len()
            );
        }
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

#[test]
fn the_queue_question_immediately_follows_the_take_entry() {
    let source = include_str!("../../swift/ApplierTake.swift");
    let field = include_str!("../../swift/Field.swift");
    let guard = "guard acknowledgement == nil, let session = session else { return }";
    let helper = "func fieldEditsQueued(_ session: UnsafeMutableRawPointer) -> Set<UInt32> {\n";
    let follows_take = |source: &str, field: &str| {
        source.contains(guard)
            && source.contains(concat!(
                "let taken = exact_canvas_take(session)\n",
                "    #else\n",
                "      let taken = exact_session_take(session)\n",
                "    #endif\n",
                "    #if FIELD\n",
                "      let queuedEdits = fieldEditsQueued(session)\n"
            ))
            && field.split_once(helper).is_some_and(|(_, body)| {
                body.starts_with(concat!(
                    "    var queued = Set<UInt32>()\n",
                    "    for id in dirtyFields.keys {\n",
                    "      worked(\"field-answer\", id)\n",
                    "      if let generation = snapshot?.node(id)?.generation,\n",
                    "        exact_session_field_edit_queued(session, id, generation)\n",
                ))
            })
    };
    assert!(
        follows_take(source, field),
        "take must ask about deferred fields before another session call"
    );
    assert_eq!(source.matches(guard).count(), 1);
    let seed = source.replace(
        guard,
        "guard acknowledgement == nil, let session = session else { if let session { _ = fieldEditsQueued(session) }; return }",
    );
    assert!(
        !follows_take(&seed, field),
        "a blocked take never asks about fields"
    );
    let anchor = "      let queuedEdits = fieldEditsQueued(session)";
    assert_eq!(source.matches(anchor).count(), 1);
    let seed = source.replace(anchor, &format!("      _ = sessionError()\n{anchor}"));
    assert!(
        !follows_take(&seed, field),
        "an intervening session call invalidates the take's queue question"
    );
    assert_eq!(field.matches(helper).count(), 1);
    let seed = field.replace(helper, &format!("{helper}    _ = sessionError()\n"));
    assert!(
        !follows_take(source, &seed),
        "an intervening session call inside the queue helper invalidates the take's question"
    );
}

#[test]
#[ignore = "stamps and launches the resident host for two UIKit Return policies"]
fn resident_keyboard_return_uses_the_stamped_plan() -> Result<()> {
    let device = Simulator::named("resident-field-return")?;
    let fixture = include_str!("navigation/field_lifetime.contract");
    let action = "    submitted = value";
    assert_eq!(fixture.matches(action).count(), 1);
    let fixture = fixture.replacen(
        action,
        "    submitted = submitted + \"[\" + value + \"]\"",
        1,
    );
    let handler = " submit=submit";
    assert_eq!(fixture.matches(handler).count(), 1);
    let no_handler = fixture.replacen(handler, "", 1);
    let out = build::product_directory("resident-field-return");
    let mut cache_keys = Vec::new();
    for (session, fixture) in [
        ("with-submit", &fixture),
        ("without-submit", &no_handler),
        ("missing-submit-installer", &fixture),
    ] {
        let directory = out.join(session).join("source");
        fs::create_dir_all(&directory).unwrap();
        let source = directory.join("app.contract");
        fs::write(&source, fixture).unwrap();
        fs::write(
            directory.join("app.json"),
            fs::read_to_string(root().join("apps/hello/app.json"))
                .unwrap()
                .replace("  \"contractEdition\": \"slate-1\",\n", ""),
        )
        .unwrap();
        let product =
            build::build_resident_from(session, &out.join(session).join("publication"), &source)?;
        cache_keys.push(
            product
                .build()
                .publication
                .as_ref()
                .unwrap()
                .cache_key
                .clone(),
        );
        if session == "missing-submit-installer" {
            use exact_apple_tool::{run, strings};
            run(
                "plutil",
                &strings(&[
                    "-remove",
                    "ExactFieldSubmit",
                    product.bundle.join("Info.plist").to_str().unwrap(),
                ]),
            )?;
            run(
                "codesign",
                &strings(&["--force", "--sign", "-", product.bundle.to_str().unwrap()]),
            )?;
        }
        device.install(&product)?;
    }
    assert_eq!(
        cache_keys[0], cache_keys[1],
        "one resident executable serves both plans"
    );
    assert_eq!(cache_keys[0], cache_keys[2]);
    run_field_xctest(&device, "testResidentKeyboardReturn")
}

#[test]
#[ignore = "links a field-only simulator product that shares the image fixture's name"]
fn a_product_name_does_not_select_the_image_field_probe() -> Result<()> {
    build::prebuild(true)?;
    let directory = build::product_directory("field-product-name");
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let source = directory.join("app.contract");
    fs::write(&source, include_str!("fields/field_submit.contract"))
        .map_err(|error| error.to_string())?;
    let product = build::build_app_from(
        Options {
            simulator: true,
            development: false,
            reference: false,
        },
        "phase-image-field",
        &source,
    )?;
    let entries = fs::read_to_string(product.bundle.parent().unwrap().join("Links.h"))
        .map_err(|error| error.to_string())?;
    assert!(entries.contains("exact_clock_shown_field_edit_queued"));
    assert!(!entries.contains("exact_images_clock_shown_field_edit_queued"));
    Ok(())
}
