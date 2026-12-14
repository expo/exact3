#[path = "hourly/mod.rs"]
mod hourly;
use exact_apple_tool::{
    build::{self, Options},
    root, Result,
};
use std::fs;

#[path = "images/links.rs"]
mod links;
#[path = "images/network.rs"]
mod network;
#[path = "images/reuse.rs"]
mod reuse;
use exact_apple_tool::{run, sdk_tool, simulator::Simulator};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[test]
#[ignore = "uses a private simulator and real URLSession against a delaying loopback server"]
fn image_loader_presented_and_six_native_mutations() -> Result<()> {
    loader_checks(false)
}
#[test]
#[ignore = "joins, cancels and rescales decode flights with real URLSession and real decoding"]
fn image_decode_flights_keep_live_interests_and_key_by_scale() -> Result<()> {
    loader_checks(true)
}
fn loader_checks(flights_only: bool) -> Result<()> {
    let server = network::Server::start();
    let name = format!(
        "image-loader-{}-{}",
        if flights_only { "flights" } else { "all" },
        std::process::id()
    );
    let out = root().join("target").join(&name);
    let product = loader_product(
        &out,
        true,
        &[
            "apple/tool/tests/images/Acceptance.swift",
            "apple/tool/tests/images/LoaderChecks.swift",
        ],
    )?;
    let mut device = Simulator::named(&name)?;
    let result = (|| -> Result<()> {
        device.install(&product)?;
        let report = device.documents(&product)?.join("images.json");
        let mut observations = vec![];
        let flight_cases = [
            ("control", ""),
            ("image-forgot-decode-flight", "decode-flight-lifetime"),
            ("image-key-without-scale", "decode-scale-key"),
        ];
        let loader_cases = [
            ("control", ""),
            ("image-fit-swapped", "object_fit"),
            ("image-full-colour-tint", "full-colour-tint"),
            ("image-stale-response", "stale-response"),
            ("image-duplicate-request", "duplicate-request"),
            ("image-decode-main", "decode-main"),
            ("image-decorative-accessible", "accessibility"),
            (
                "image-failed-replacement-cleared",
                "failed-replacement-cleared",
            ),
            ("image-status-refused", "image-status-body"),
        ];
        let cases: &[(&str, &str)] = if flights_only {
            &flight_cases
        } else {
            &loader_cases
        };
        for &(seed, expected) in cases {
            let _ = fs::remove_file(&report);
            let prefix = format!("run-{}/{seed}", std::process::id());
            let base = format!("{}/{prefix}", server.base);
            let mut args = vec!["--base", base.as_str(), "--seed", seed];
            if flights_only {
                args.push("--flights-only");
            }
            let pid = device.start(&product, &args)?;
            let mut row = image_report(&mut device, pid, &report, seed)?;
            let count = *server
                .counts
                .lock()
                .unwrap()
                .get(&format!(
                    "/{prefix}/{}",
                    if flights_only {
                        "decode-flight/fast"
                    } else {
                        "image"
                    }
                ))
                .unwrap_or(&0);
            assert!(
                count >= 1,
                "{seed} did not reach the real server: {:?}; readback {row}",
                server.counts.lock().unwrap()
            );
            if count != 1 || row["imageRequests"] != 1 {
                row["failures"]
                    .as_array_mut()
                    .unwrap()
                    .push("duplicate-request".into());
            }
            let failures = row["failures"].as_array().unwrap();
            eprintln!("{seed}: requests={count} failures={failures:?}");
            if expected.is_empty() {
                assert!(failures.is_empty(), "control: {row}");
            } else {
                assert!(
                    failures.iter().any(|f| f == expected),
                    "seed {seed} escaped: {row}"
                );
            }
            observations
                .push(serde_json::json!({"seed":seed,"readback":row,"serverRequests":count}));
        }
        fs::write(
            out.join("readbacks.json"),
            serde_json::to_vec_pretty(&observations).unwrap(),
        )
        .unwrap();
        if !flights_only {
            reuse::same_turn(&mut device, &out.join("same-turn"))?;
            reuse::check(&mut device, &out.join("reuse"))?;
        }
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

fn image_report(
    device: &mut Simulator,
    pid: i32,
    report: &std::path::Path,
    label: &str,
) -> Result<Value> {
    let until = Instant::now() + Duration::from_secs(30);
    while !report.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    let read = fs::read(report)
        .map_err(|e| format!("{label}: image acceptance produced no readback: {e}"));
    device.stop(pid)?;
    Ok(serde_json::from_slice(&read?).unwrap())
}

fn loader_product(
    out: &std::path::Path,
    development: bool,
    checks: &[&str],
) -> Result<build::Product> {
    let bundle = out.join("Images.app");
    fs::create_dir_all(&bundle).unwrap();
    let sdk = sdk_tool(
        "xcrun",
        &[
            "--sdk".into(),
            "iphonesimulator".into(),
            "--show-sdk-path".into(),
        ],
    )?;
    let executable = bundle.join("Images");
    let mut args: Vec<String> = [
        "--sdk",
        "iphonesimulator",
        "swiftc",
        "-parse-as-library",
        "-D",
        "IMAGE_CONTROL_HIT",
        "-Osize",
        "-target",
        "arm64-apple-ios16.0-simulator",
        "-sdk",
        &sdk,
    ]
    .into_iter()
    .map(String::from)
    .collect();
    if development {
        args.extend(["-D".into(), "DEVELOPMENT".into()]);
    }
    let links = out.join("Links.swift");
    fs::write(&links, links::loader_links()).map_err(|error| error.to_string())?;
    args.push(links.display().to_string());
    for file in [
        "apple/image-pipeline/ImageDecodeScheduler.swift",
        "apple/image-pipeline/ImageDiskCache.swift",
        "apple/image-pipeline/ImagePixels.swift",
    ] {
        args.push(root().join(file).display().to_string());
    }
    for file in [
        "apple/swift/ImageLoader.swift",
        "apple/swift/ImageView.swift",
    ] {
        let path = if development {
            build::seed_patches::stage_file(
                &root().join(file),
                &out.join("seeded_swift"),
                build::seed_patches::SeedSelection::All,
            )?
        } else {
            root().join(file)
        };
        args.push(path.display().to_string());
    }
    for file in checks {
        args.push(root().join(file).display().to_string());
    }
    args.extend(["-o".into(), executable.display().to_string()]);
    exact_apple_tool::run_swift(&args, out)?;
    fs::write(bundle.join("Info.plist"), r#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>org.exact.images.acceptance</string><key>CFBundleExecutable</key><string>Images</string><key>CFBundleName</key><string>Images</string><key>CFBundlePackageType</key><string>APPL</string><key>CFBundleVersion</key><string>1</string><key>MinimumOSVersion</key><string>16.0</string><key>UIApplicationSceneManifest</key><dict><key>UIApplicationSupportsMultipleScenes</key><false/></dict><key>NSAppTransportSecurity</key><dict><key>NSAllowsLocalNetworking</key><true/></dict></dict></plist>"#).unwrap();
    fs::write(bundle.join("sample.png"), network::png(40, 20)).unwrap();
    // TIFF orientation 6 turns this 40 by 20 PNG a quarter turn clockwise.
    let rotated = fs::File::create(bundle.join("rotated.png")).unwrap();
    let orientation = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    let encoder = png::Encoder::new(rotated, 40, 20);
    let mut writer = encoder.write_header().unwrap();
    writer.write_chunk(png::chunk::eXIf, orientation).unwrap();
    writer.write_image_data(&[128; 800]).unwrap();
    writer.finish().unwrap();
    run(
        "/usr/bin/codesign",
        &[
            "--force".into(),
            "--sign".into(),
            "-".into(),
            bundle.display().to_string(),
        ],
    )?;
    Ok(build::Product {
        bundle,
        executable,
        identifier: "org.exact.images.acceptance".into(),
        executable_bytes: 0,
        bundle_bytes: 0,
        ledger: BTreeMap::new(),
    })
}

#[path = "images/admission.rs"]
mod admission;

#[path = "images/product.rs"]
mod product;

#[path = "images/schema.rs"]
mod schema;

#[path = "../../images/export.rs"]
mod export;

#[path = "images/natural.rs"]
mod natural;

#[path = "images/bytes.rs"]
mod bytes;

#[path = "images/accessibility.rs"]
mod accessibility;

#[path = "images/report_identity.rs"]
mod report_identity;
